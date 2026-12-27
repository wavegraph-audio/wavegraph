//! Two stereo sample players feeding a WaveGraph patch and its default system output.

extern crate alloc;

mod diagnostics;
mod level;
mod pitch;
mod platter;
use self::alloc::sync::Arc;
use crate::{
    analysis::DetectedTempo,
    fx::{DeckFx, FxSettings, FxStorage},
    hot_cues::Bank,
};
use core::{
    cell::Cell,
    num::NonZeroU32,
    sync::atomic::{AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering},
    time::Duration,
};
pub(crate) use diagnostics::Headroom;
use diagnostics::{Diagnostics, HeadroomEvents, SourceGap};
pub(crate) use level::UNITY;
use level::{Channel, Gain};
pub(crate) use pitch::{Pitch, SUBFRAMES};
use std::{
    io,
    sync::{
        Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, TryRecvError},
    },
    thread,
    time::Instant,
};
use wavegraph::{SAMPLE_RATE, SystemOutput};
use wavegraph_audio::{Block, FRAMES, Playback, Submission, cpal::Status};
use wavegraph_compiler::{CompiledPatch, NodeSpec};
use wavegraph_controller::Jog;
use wavegraph_core::sample::I24;
use wavegraph_core::{Port, Process, ProcessContext};
use wavegraph_dsp::{bytecode::Program, dsp::Software};
use wavegraph_media::{CHUNK_FRAMES, Clip, Extent, FRAME_BYTES};
use wavegraph_sampler::{Message, StereoSampler, StereoStretcher};

// Both playback paths can borrow one PCM page or join two neighboring pages.
type PcmScratch = [u8; StereoStretcher::INPUT_FRAMES * FRAME_BYTES];
const _: () = assert!(Pitch::WINDOW <= StereoStretcher::INPUT_FRAMES);
const _: () = assert!(StereoStretcher::INPUT_FRAMES <= CHUNK_FRAMES);

#[derive(Clone, Default)]
struct Deck {
    pcm: Arc<Clip>,
    tempo: Option<Arc<DetectedTempo>>,
    frame: usize,
    fraction: usize,
    pitch: Pitch,
    key_lock: bool,
    stretcher: StereoStretcher,
    platter: platter::Platter,
    cue_point: usize,
    auto_cue: AutoCue,
    cue_button: CueButton,
    playing: bool,
    // Output frames spent draining effects since the last dry sample.
    tail_frame: Option<usize>,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum AutoCue {
    #[default]
    Off,
    CueAndPlayhead,
    CueOnly,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum CueButton {
    #[default]
    Up,
    Down,
    Preview,
}

impl Deck {
    fn update_auto_cue(&mut self, extent: Extent) {
        if self.auto_cue == AutoCue::Off || self.cue_button == CueButton::Preview {
            return;
        }
        // A sidecar can know the onset before the decoder has published its samples.
        if let Some(frame) = self.tempo.as_ref().and_then(|t| t.first_transient())
            && frame < extent.frames
        {
            self.cue_point = frame;
            if self.auto_cue == AutoCue::CueAndPlayhead {
                // The deck is still paused exactly as load left it.
                self.frame = frame;
            }
            self.auto_cue = AutoCue::Off;
        }
    }

    fn jump(&mut self, frame: usize, fx: &mut DeckFx<'_>) {
        self.platter = Default::default();
        self.stretcher.reset();
        fx.reset();
        self.tail_frame = None;
        self.frame = frame;
        self.fraction = 0;
    }

    fn apply(&mut self, action: Transport, fx: &mut DeckFx<'_>) {
        let extent = self.pcm.extent();
        let transport_gesture = !matches!(
            action,
            Transport::Load(..)
                | Transport::Cue(false)
                | Transport::Jog(Jog::Touch(false) | Jog::Top(0) | Jog::Ring(0), ..)
        );
        if transport_gesture {
            // Use an already playable onset even if its UI notification is still queued.
            self.update_auto_cue(extent);
        }
        let at_end = extent.complete && self.frame >= extent.frames;
        match action {
            Transport::Load(pcm, tempo) => {
                self.pcm = pcm;
                self.tempo = tempo;
                self.jump(0, fx);
                self.cue_point = 0;
                self.cue_button = CueButton::Up;
                self.playing = false;
                self.auto_cue = AutoCue::CueAndPlayhead;
            }
            Transport::TogglePlayback if self.cue_button == CueButton::Preview => {
                // Play during a cue audition latches playback past the button release.
                if !self.playing {
                    // The audition may already have reached EOF.
                    self.jump(self.cue_point, fx);
                    self.playing = self.frame < extent.frames;
                }
                self.cue_button = CueButton::Down;
            }
            Transport::TogglePlayback => {
                let starting = !self.playing;
                if starting && at_end {
                    self.jump(0, fx);
                } else if !starting {
                    fx.reset();
                    self.tail_frame = None;
                    self.platter.clear_bend();
                }
                self.playing = starting && (!extent.complete || extent.frames != 0);
            }
            Transport::Seek(frame) => {
                self.jump(
                    if extent.complete {
                        frame.min(extent.frames)
                    } else {
                        frame
                    },
                    fx,
                );
                self.playing &= self.cue_button != CueButton::Preview;
                self.cue_button = CueButton::Up;
                self.playing &= !extent.complete || self.frame < extent.frames;
            }
            Transport::Rewind => {
                self.jump(0, fx);
                self.playing = false;
                self.cue_button = CueButton::Up;
            }
            Transport::HotCue { bank, slot, clear } => {
                let head = self.platter.destination(self.frame);
                let record = (head < extent.frames).then_some(head);
                let Some(target) = bank.press(slot, clear, record) else {
                    // Setting or clearing a pad leaves the pending main auto-cue alone.
                    return;
                };
                if extent.complete && target >= extent.frames {
                    return;
                }
                self.jump(target, fx);
                self.cue_button = CueButton::Up;
                self.playing = true;
            }
            Transport::Cue(true) if self.cue_button == CueButton::Up && extent.frames != 0 => {
                self.cue_button = CueButton::Down;
                let frame = self.platter.destination(self.frame);
                if self.playing || frame >= extent.frames {
                    self.jump(self.cue_point, fx);
                    self.playing = false;
                } else if frame == self.cue_point {
                    self.jump(frame, fx);
                    self.cue_button = CueButton::Preview;
                    self.playing = true;
                } else {
                    self.jump(frame, fx);
                    self.cue_point = frame;
                    self.auto_cue = AutoCue::Off;
                }
            }
            Transport::Cue(false) => {
                if self.cue_button == CueButton::Preview {
                    self.jump(self.cue_point, fx);
                    self.playing = false;
                }
                self.cue_button = CueButton::Up;
            }
            Transport::Cue(true) => {}
            Transport::Jog(gesture, shifted, ticks_per_turn) => {
                self.jog(gesture, shifted, ticks_per_turn, extent, fx);
            }
        }
        if transport_gesture && self.auto_cue == AutoCue::CueAndPlayhead {
            // After a transport gesture, a late onset may only move the main cue.
            self.auto_cue = AutoCue::CueOnly;
        }
    }

    fn voice<'a, 'storage>(
        &'a mut self,
        fx: &'a mut DeckFx<'storage>,
        level: u8,
        channel: &'a mut Channel,
        shared: &'a Shared,
        index: usize,
        extent: &'a Cell<Extent>,
    ) -> Voice<'a, 'storage> {
        Voice {
            deck: self,
            fx,
            level: i32::from(level),
            channel,
            meter: &shared.meters[index],
            snapshot: &shared.positions[index],
            source_gap: &shared.source_gaps[index],
            extent,
            scratch: [0; StereoStretcher::INPUT_FRAMES * FRAME_BYTES],
        }
    }
}

struct Voice<'a, 'storage> {
    deck: &'a mut Deck,
    fx: &'a mut DeckFx<'storage>,
    level: i32,
    channel: &'a mut Channel,
    meter: &'a AtomicU32,
    snapshot: &'a AtomicU64,
    source_gap: &'a SourceGap,
    extent: &'a Cell<Extent>,
    scratch: PcmScratch,
}

impl Process<Message, I24> for Voice<'_, '_> {
    fn inlets(&self) -> &[Port] {
        &[]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal, Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        let deck = &mut *self.deck;
        let before = (deck.frame, deck.playing);
        let extent = self.extent.get();
        let elapsed = deck.tail_frame.unwrap_or(0);
        let pitch = deck.platter.playback_pitch(deck.pitch, cx.frames);
        self.fx.pitch = pitch;
        let position = deck.frame.saturating_add(pitch.source_frames(elapsed));
        let fraction = deck.fraction;
        let count = if deck.platter.scrubbing() {
            deck.render_platter(extent, cx)
        } else {
            let count = deck.render_pcm(pitch, extent, &mut self.scratch, cx);
            if deck.playing && !extent.complete && count < cx.frames {
                self.source_gap
                    .record(cx.frames.saturating_sub(count), deck.frame, extent.frames);
            }
            count
        };
        // A buffering deck freezes its musical clock. At a confirmed EOF the
        // sampler's zero-filled suffix lets the echo and reverb ring out.
        let eof = extent.complete && deck.frame >= extent.frames && !deck.platter.scrubbing();
        let frames = if eof && count != 0 {
            cx.frames
        } else if eof && (deck.playing || deck.tail_frame.is_some()) {
            self.fx.remaining_tail(elapsed).min(cx.frames)
        } else {
            count
        };
        if frames != 0 {
            let [left, right] = &mut *cx.outputs else {
                unreachable!("stereo deck outlets")
            };
            let timing = deck.tempo.as_ref().and_then(|tempo| tempo.snapshot().0);
            self.fx.process(
                &mut left[..frames],
                &mut right[..frames],
                timing,
                position,
                fraction,
            );
        }
        self.channel.mix(cx.outputs, frames, self.level);
        // A streaming frontier can move. Only a confirmed EOF stops transport.
        if eof {
            let elapsed = elapsed.saturating_add(frames.saturating_sub(count));
            deck.tail_frame =
                (frames != 0 && self.fx.remaining_tail(elapsed) != 0).then_some(elapsed);
            deck.frame = extent.frames;
            deck.fraction = 0;
            deck.playing = false;
        }
        self.channel.publish(self.meter, deck.tail_frame.is_some());
        if before != (deck.frame, deck.playing) {
            publish(self.snapshot, deck.frame, deck.playing);
        }
    }
}

fn publish(snapshot: &AtomicU64, frame: usize, playing: bool) {
    snapshot.store((frame as u64) << 1 | u64::from(playing), Ordering::Relaxed);
}

#[derive(Default)]
struct Shared {
    positions: [AtomicU64; 2],
    hot_cues: [AtomicU8; 2],
    // Zero means no loaded track. Otherwise store the cue frame plus one.
    cues: [AtomicUsize; 2],
    meters: [AtomicU32; 2],
    source_gaps: [SourceGap; 2],
    headroom: HeadroomEvents,
    error: Mutex<Option<String>>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DeckPosition {
    pub(crate) frame: usize,
    pub(crate) playing: bool,
    pub(crate) cue: Option<usize>,
    pub(crate) hot_cues: u8,
}

impl DeckPosition {
    pub(crate) fn at_cue(self) -> bool {
        !self.playing && self.cue == Some(self.frame)
    }
}

impl Shared {
    fn set_error(&self, error: Option<String>) {
        let mut previous = self.error.lock().expect("audio status");
        if *previous != error {
            if let Some(detail) = &error {
                tracing::error!(%detail, "audio output error");
            }
            *previous = error;
        }
    }

    fn position(&self, deck: usize) -> DeckPosition {
        let head = self.positions[deck].load(Ordering::Relaxed);
        DeckPosition {
            frame: usize::try_from(head >> 1).expect("published frame index fits usize"),
            playing: head & 1 != 0,
            cue: self.cues[deck].load(Ordering::Relaxed).checked_sub(1),
            hot_cues: self.hot_cues[deck].load(Ordering::Relaxed),
        }
    }
}

pub(super) enum Transport {
    Load(Arc<Clip>, Option<Arc<DetectedTempo>>),
    TogglePlayback,
    Seek(usize),
    Cue(bool),
    HotCue {
        bank: Arc<Bank>,
        slot: u8,
        clear: bool,
    },
    Rewind,
    // Keep the source wheel's resolution with queued gestures across reconnects.
    Jog(Jog, bool, u16),
}

enum Command {
    Deck(usize, Transport),
    RefreshCue(usize),
    InstantDouble(usize),
    Fade(u8),
    Pitch(usize, Pitch),
    KeyLock(usize, bool),
    Volume(Bus, u8),
    Fx(usize, FxSettings),
    Flush(mpsc::Sender<()>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Bus {
    Deck(usize),
    Master,
}

struct Graph<'storage> {
    decks: [Deck; 2],
    fx: [DeckFx<'storage>; 2],
    fade: u8,
    channels: [Channel; 2],
    master: Gain,
}

impl<'storage> Graph<'storage> {
    fn new(storage: &'storage mut [FxStorage; 2]) -> Self {
        Self {
            decks: Default::default(),
            fx: storage.each_mut().map(DeckFx::new),
            fade: 64,
            channels: Default::default(),
            master: Gain::default(),
        }
    }

    fn apply(&mut self, command: Command, shared: &Shared) {
        let changed = match command {
            Command::Flush(done) => {
                let _ = done.send(());
                return;
            }
            Command::Deck(id, action) => {
                self.decks[id].apply(action, &mut self.fx[id]);
                id
            }
            Command::RefreshCue(id) => id,
            Command::InstantDouble(source) => {
                if self.decks[source].pcm.available_frames() == 0 {
                    return;
                }
                let target = source ^ 1;
                self.decks[target] = self.decks[source].clone();
                // Buttons and fingers stay on the physical source deck.
                self.decks[target].cue_button = CueButton::Up;
                self.decks[target].platter = Default::default();
                self.decks[target].tail_frame = None;
                self.fx[target].reset();
                target
            }
            Command::Fade(level) => {
                self.fade = level;
                return;
            }
            Command::Fx(id, settings) => {
                self.fx[id].set_settings(settings);
                return;
            }
            Command::Pitch(id, pitch) => {
                self.decks[id].pitch = pitch;
                return;
            }
            Command::KeyLock(id, enabled) => {
                self.decks[id].key_lock = enabled;
                return;
            }
            Command::Volume(bus, value) => {
                let gain = match bus {
                    Bus::Deck(id) => &mut self.channels[id].gain,
                    Bus::Master => &mut self.master,
                };
                gain.target = value.min(UNITY);
                return;
            }
        };
        let deck = &mut self.decks[changed];
        let extent = deck.pcm.extent();
        deck.update_auto_cue(extent);
        shared.cues[changed].store(
            if extent.frames == 0 {
                0
            } else {
                deck.cue_point.saturating_add(1)
            },
            Ordering::Relaxed,
        );
        publish(&shared.positions[changed], deck.frame, deck.playing);
    }

    // Bind the patch once per transport change. Take one availability snapshot
    // per clip per block so doubles stay sample-aligned if new PCM arrives
    // between the two sampler calls.
    fn with_renderer<R>(
        &mut self,
        shared: &Shared,
        program: &Program<'_, 4, 2>,
        outputs: [u8; 2],
        run: impl FnOnce(&mut dyn FnMut(&mut Block)) -> R,
    ) -> R {
        let clips = self.decks.each_ref().map(|deck| deck.pcm.clone());
        let doubled = Arc::ptr_eq(&clips[0], &clips[1]);
        let extents = clips.each_ref().map(|clip| Cell::new(clip.extent()));
        let [a, b] = &mut self.decks;
        let [fx_a, fx_b] = &mut self.fx;
        let [channel_a, channel_b] = &mut self.channels;
        let mut a = a.voice(
            fx_a,
            128_u8.saturating_sub(self.fade),
            channel_a,
            shared,
            0,
            &extents[0],
        );
        let mut b = b.voice(fx_b, self.fade, channel_b, shared, 1, &extents[1]);
        let mut nodes = [&mut a, &mut b];
        let mut patch = program
            .bind_nodes(&mut nodes)
            .expect("bundled two-deck wiring");
        let mut buses = [[I24::default(); FRAMES]; 6];
        let [left, right] = outputs.map(usize::from);
        run(&mut |out| {
            let first = clips[0].extent();
            extents[0].set(first);
            extents[1].set(if doubled { first } else { clips[1].extent() });
            patch
                .render(&mut Software, &mut buses, &[], |_, e| Err(e))
                .expect("fixed stereo graph has six buses");
            for (i, frame) in out.iter_mut().enumerate() {
                *frame = [buses[left][i].inner(), buses[right][i].inner()];
            }
            if !self.master.unity() {
                for frame in out {
                    let gain = self.master.next();
                    *frame = frame.map(|s| s.saturating_mul(gain) >> 7);
                }
            }
        })
    }
}

fn compile_decks() -> io::Result<CompiledPatch> {
    wavegraph_compiler::compile(include_str!("decks.wg"), |kind| {
        (kind == "deck").then_some(NodeSpec {
            inputs: &[],
            outputs: &["left", "right"],
        })
    })
    .map_err(io::Error::other)
}

/// UI end of the playback worker. The system audio queue paces both decks.
pub(crate) struct Audio {
    commands: Option<mpsc::Sender<Command>>,
    worker: Option<thread::JoinHandle<()>>,
    shared: Arc<Shared>,
}

impl Audio {
    pub(crate) fn open() -> io::Result<Self> {
        let compiled = compile_decks()?;
        let shared = Arc::<Shared>::default();
        let state = shared.clone();
        let (send, receive) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("wavegraph-dj audio".into())
            .spawn(move || {
                if let Err(error) = play(receive, &state, &compiled) {
                    state.set_error(Some(error.to_string()));
                }
            })?;
        Ok(Self {
            commands: Some(send),
            worker: Some(worker),
            shared,
        })
    }

    fn send(&self, command: Command) {
        if let Some(tx) = &self.commands
            && let Err(error) = tx.send(command)
        {
            tracing::error!(%error, "could not deliver command to audio worker");
        }
    }

    pub(crate) fn load(&self, deck: usize, clip: Arc<Clip>, tempo: Option<Arc<DetectedTempo>>) {
        self.send(Command::Deck(deck, Transport::Load(clip, tempo)));
    }

    pub(crate) fn set_fx(&self, deck: usize, settings: FxSettings) {
        self.send(Command::Fx(deck, settings));
    }

    pub(crate) fn set_pitch(&self, deck: usize, pitch: Pitch) {
        self.send(Command::Pitch(deck, pitch));
    }

    pub(crate) fn set_key_lock(&self, deck: usize, enabled: bool) {
        self.send(Command::KeyLock(deck, enabled));
    }

    pub(crate) fn set_volume(&self, bus: Bus, value: u8) {
        self.send(Command::Volume(bus, value));
    }

    pub(crate) fn meter(&self, deck: usize) -> ([u16; 2], bool) {
        level::read(&self.shared.meters[deck])
    }

    pub(crate) fn take_headroom(&self) -> Headroom {
        self.shared.headroom.take()
    }

    /// Copy the source track and transport to the other deck at the next block
    /// boundary. Both players then own independent cursors over the same PCM.
    pub(crate) fn instant_double(&self, source: usize) {
        self.send(Command::InstantDouble(source));
    }

    pub(crate) fn transport(&self, deck: usize, action: Transport) {
        self.send(Command::Deck(deck, action));
    }

    pub(crate) fn refresh_cue(&self, deck: usize) {
        self.send(Command::RefreshCue(deck));
    }

    /// Drain pending pad gestures before the cue file worker flushes on exit.
    pub(crate) fn flush(&self) {
        let (done, wait) = mpsc::channel();
        self.send(Command::Flush(done));
        let _ = wait.recv();
    }

    pub(crate) fn set_crossfader(&self, position: f32) {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "The clamped, rounded fader position maps to an integer in 0..=128."
        )]
        let level = (position.clamp(0.0, 1.0) * 128.0).round() as u8;
        self.send(Command::Fade(level));
    }

    pub(crate) fn position(&self, deck: usize) -> DeckPosition {
        self.shared.position(deck)
    }

    pub(crate) fn set_pad_lights(&self, deck: usize, occupied: u8) {
        self.shared.hot_cues[deck].store(occupied, Ordering::Relaxed);
    }

    pub(crate) fn error(&self) -> Option<String> {
        self.shared.error.lock().expect("audio status").clone()
    }

    pub(crate) fn positions_snapshot(
        &self,
    ) -> impl Fn() -> [DeckPosition; 2] + Send + Clone + use<> {
        let shared = self.shared.clone();
        move || core::array::from_fn(|id| shared.position(id))
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        drop(self.commands.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn play(commands: Receiver<Command>, shared: &Shared, compiled: &CompiledPatch) -> io::Result<()> {
    let rate = NonZeroU32::new(SAMPLE_RATE).expect("positive engine clock");
    let mut output = SystemOutput::new(rate)?;
    let program = Program::decode(&compiled.bytecode)
        .map_err(|e| io::Error::other(format!("deck patch: {e:?}")))?;
    let mut storage = Default::default();
    let mut graph = Graph::new(&mut storage);
    let mut last_scan = None;
    let mut diagnostics = Diagnostics::new();
    loop {
        // Drain pending transport changes in order before borrowing either clip.
        for command in commands.try_iter().take(64) {
            graph.apply(command, shared);
        }
        let next = graph.with_renderer(shared, &program, compiled.outputs, |render| {
            loop {
                match commands.try_recv() {
                    Ok(command) => break Some(command),
                    Err(TryRecvError::Disconnected) => break None,
                    Err(TryRecvError::Empty) => (),
                }
                if (!cfg!(windows) || !output.is_online())
                    && last_scan.is_none_or(|at: Instant| at.elapsed() >= Duration::from_secs(1))
                {
                    let start = Instant::now();
                    let status = output.refresh();
                    diagnostics.scanned(start.elapsed());
                    if matches!(status, Ok(Status::Opened | Status::Offline)) {
                        diagnostics.set_stream(output.monitor(), shared);
                    } else if status.is_err() {
                        diagnostics.report(shared);
                    }
                    shared.set_error(match status {
                        Ok(Status::Opened | Status::Running) => None,
                        Ok(Status::Offline) => Some("Waiting for a default audio output".into()),
                        Err(e) => Some(e.to_string()),
                    });
                    last_scan = Some(Instant::now());
                }
                if output.is_online() {
                    let start = Instant::now();
                    match output.render(|out, ()| render(out)) {
                        Ok(submission) => {
                            diagnostics.submitted(start, submission, shared);
                            if submission == Submission::Written {
                                continue;
                            }
                        }
                        Err(e) => {
                            diagnostics.report(shared);
                            shared.set_error(Some(e.to_string()));
                        }
                    }
                }
                let delay = if output.is_online() { 1 } else { 20 };
                match commands.recv_timeout(Duration::from_millis(delay)) {
                    Ok(command) => break Some(command),
                    Err(RecvTimeoutError::Disconnected) => break None,
                    Err(RecvTimeoutError::Timeout) => (),
                }
            }
        });
        let Some(command) = next else {
            drop(output);
            diagnostics.report(shared);
            return Ok(());
        };
        graph.apply(command, shared);
    }
}

#[cfg(test)]
mod tests {
    mod key_lock;
    mod transport;

    use super::*;

    fn render_block(graph: &mut Graph<'_>, state: &Shared) -> Block {
        let patch = compile_decks().expect("compile decks");
        let program = Program::decode(&patch.bytecode).expect("valid bytecode");
        let mut block = [[0; 2]; FRAMES];
        graph.with_renderer(state, &program, patch.outputs, |render| render(&mut block));
        block
    }

    fn pack(samples: &[[i16; 2]]) -> Vec<u8> {
        samples
            .as_flattened()
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect()
    }

    fn fixture(samples: &[[i16; 2]]) -> Arc<Clip> {
        let (mut writer, clip) = Clip::channel();
        for chunk in samples.chunks(CHUNK_FRAMES) {
            writer.append(pack(chunk)).expect("publish PCM");
        }
        drop(writer);
        clip
    }

    #[test]
    fn varispeed_interpolates_across_pages_and_doubles_at_fractional_phase() {
        let state = Shared::default();
        let mut storage = Default::default();
        let mut graph = Graph::new(&mut storage);
        let start = CHUNK_FRAMES - 5;
        let ramp: Vec<_> = (0..CHUNK_FRAMES * 2)
            .map(|i| {
                let x = i16::try_from(i).expect("short ramp");
                [x, -x]
            })
            .collect();
        graph.apply(
            Command::Deck(0, Transport::Load(fixture(&ramp), None)),
            &state,
        );
        graph.apply(Command::Fade(0), &state);
        graph.apply(Command::Deck(0, Transport::TogglePlayback), &state);
        for offset in [-800, 800] {
            let pitch = Pitch::new(offset);
            graph.apply(Command::Pitch(0, pitch), &state);
            graph.apply(Command::Deck(0, Transport::Seek(start)), &state);
            let output = render_block(&mut graph, &state);
            for (i, sample) in output.into_iter().enumerate() {
                let pos =
                    (start * 10_000) + i * 10_000_usize.saturating_add_signed(offset as isize);
                let expected = i32::try_from(pos * 256 / 10_000).expect("Q23");
                assert_eq!(sample, [expected, -expected]);
            }
            assert_ne!(graph.decks[0].fraction, 0);
            graph.apply(Command::InstantDouble(0), &state);
            assert_eq!(graph.decks[1].fraction, graph.decks[0].fraction);
            assert_eq!(graph.decks[1].pitch, pitch);
            assert_eq!(graph.decks[1].frame, graph.decks[0].frame);
        }
    }

    #[test]
    fn fractional_reader_waits_for_its_neighbor_and_finishes_at_the_exact_eof() {
        let state = Shared::default();
        let mut storage = Default::default();
        let mut graph = Graph::new(&mut storage);
        let (mut writer, clip) = Clip::channel();
        writer
            .append(pack(&[[1000, -1000]; CHUNK_FRAMES]))
            .expect("first page");
        graph.apply(Command::Deck(0, Transport::Load(clip, None)), &state);
        graph.apply(Command::Pitch(0, Pitch::new(-800)), &state);
        graph.apply(Command::Deck(0, Transport::Seek(CHUNK_FRAMES - 1)), &state);
        graph.apply(Command::Deck(0, Transport::TogglePlayback), &state);
        graph.apply(Command::Fade(0), &state);
        let first = render_block(&mut graph, &state);
        assert_eq!(first[0], [256000, -256000]);
        assert_eq!(first[1..], [[0; 2]; FRAMES - 1]);
        assert_eq!(render_block(&mut graph, &state), [[0; 2]; FRAMES]);
        assert_eq!(state.source_gaps[0].take_missing(), (2 * FRAMES - 1) as u64);
        assert_eq!(state.source_gaps[1].take_missing(), 0);
        assert_eq!(
            (graph.decks[0].frame, graph.decks[0].fraction),
            (CHUNK_FRAMES - 1, 9200)
        );
        writer.append(pack(&[[2000, -2000]])).expect("last frame");
        drop(writer);
        let last = render_block(&mut graph, &state);
        assert_eq!(last[0], [1920 << 8, -(1920 << 8)]);
        assert_eq!(last[1], [2000 << 8, -(2000 << 8)]);
        assert!(last[2..].iter().all(|frame| *frame == [0; 2]));
        assert_eq!(graph.decks[0].frame, CHUNK_FRAMES + 1);
        assert!(!graph.decks[0].playing);
        assert_eq!(state.source_gaps[0].take_missing(), 0);
    }

    #[test]
    fn channel_meter_precedes_crossfade_and_master_and_follows_channel_gain() {
        let state = Shared::default();
        let mut storage = Default::default();
        let mut graph = Graph::new(&mut storage);
        let clip = fixture(&vec![[8192, -4096]; FRAMES * 28]);
        graph.apply(Command::Deck(0, Transport::Load(clip, None)), &state);
        graph.apply(Command::Deck(0, Transport::TogglePlayback), &state);
        graph.apply(Command::Fade(128), &state);
        for _ in 0..12 {
            assert_eq!(render_block(&mut graph, &state), [[0; 2]; FRAMES]);
        }
        let (peak, active) = level::read(&state.meters[0]);
        assert!(active && peak[0] > peak[1] && peak[1] > 0);
        assert_eq!(level::read(&state.meters[1]), ([0; 2], false));
        graph.apply(Command::Fade(0), &state);
        graph.apply(Command::Volume(Bus::Deck(0), 64), &state);
        graph.apply(Command::Volume(Bus::Master, 64), &state);
        let slew = render_block(&mut graph, &state);
        assert!(slew[0][0] > slew[FRAMES - 1][0]);
        assert_eq!(
            render_block(&mut graph, &state),
            [[8192 << 6, -(4096 << 6)]; FRAMES]
        );
        graph.apply(Command::Volume(Bus::Master, 0), &state);
        render_block(&mut graph, &state);
        assert_eq!(render_block(&mut graph, &state), [[0; 2]; FRAMES]);
        assert!(level::read(&state.meters[0]).1);
        graph.apply(Command::Volume(Bus::Deck(0), 0), &state);
        for _ in 0..256 {
            render_block(&mut graph, &state);
        }
        assert_eq!(level::read(&state.meters[0]), ([0; 2], false));
    }

    #[test]
    fn deck_echoes_follow_their_own_tempos_and_survive_natural_eof() {
        use core::num::NonZeroU16;
        use wavegraph_fx::BeatDivision;

        let mut storage = Default::default();
        let mut graph = Graph::new(&mut storage);
        let state = Shared::default();
        let division = BeatDivision::from_ratio(1, 4).expect("quarter beat");
        let impulse = 8192;
        let (mut writer, streaming) = Clip::channel();
        writer
            .append(pack(&[[0, impulse]]))
            .expect("publish impulse");
        for (id, (clip, bpm, depth)) in
            [(fixture(&[[impulse, 0]]), 1000, 64), (streaming, 1250, 128)]
                .into_iter()
                .enumerate()
        {
            // Echo only needs the interval; B also has a transient anchor.
            let tempo = Arc::new(DetectedTempo::fixed(
                NonZeroU16::new(bpm).expect("tempo"),
                (id == 1).then_some(0),
            ));
            graph.apply(
                Command::Deck(id, Transport::Load(clip, Some(tempo))),
                &state,
            );
            graph.apply(
                Command::Fx(
                    id,
                    FxSettings {
                        enabled: true,
                        division,
                        depth,
                        ..Default::default()
                    },
                ),
                &state,
            );
            graph.apply(Command::Deck(id, Transport::TogglePlayback), &state);
        }
        let patch = compile_decks().expect("compile decks");
        let program = Program::decode(&patch.bytecode).expect("valid bytecode");
        let capture = |graph: &mut Graph<'_>| -> Vec<[i32; 2]> {
            graph.with_renderer(&state, &program, patch.outputs, |render| {
                (0..7000_usize.div_ceil(FRAMES))
                    .flat_map(|_| {
                        let mut block = [[0; 2]; FRAMES];
                        render(&mut block);
                        block
                    })
                    .collect()
            })
        };
        assert_eq!(render_block(&mut graph, &state)[0], [1 << 20, 1 << 20]);
        assert!(graph.decks[1].playing); // B has reached a streaming frontier.
        assert_eq!(render_block(&mut graph, &state), [[0; 2]; FRAMES]);
        drop(writer);
        let mix = capture(&mut graph);
        // 44.1 kHz, quarter of a beat. A ran for two blocks. B consumed one
        // sample, then froze until EOF confirmed its remaining input was silence.
        assert!(mix[..5292 - 1].iter().all(|&v| v == [0, 0]));
        assert_eq!(mix[5292 - 1], [0, 1 << 20]);
        assert_eq!(mix[6615 - 2 * FRAMES], [1 << 19, 0]);
        assert!(graph.decks.iter().all(|d| d.frame == 1 && !d.playing));

        // A double replaces the clip and clears B's old right-channel echo.
        // B keeps its full-depth setting as it plays A's 100 BPM left impulse.
        graph.apply(Command::InstantDouble(0), &state);
        graph.apply(Command::Fade(128), &state);
        graph.apply(Command::Deck(1, Transport::TogglePlayback), &state);
        let doubled = capture(&mut graph);
        assert!(doubled[1..6615].iter().all(|&v| v == [0, 0]));
        assert_eq!(doubled[6615], [1 << 21, 0]);
    }

    #[test]
    fn seeking_and_doubling_take_the_slicer_phase_from_the_loaded_clip() {
        use crate::fx::BeatEffect;
        use core::num::NonZeroU16;
        use wavegraph_fx::BeatDivision;

        let mut storage = Default::default();
        let mut graph = Graph::new(&mut storage);
        let shared = Shared::default();
        let settings = FxSettings {
            beat: BeatEffect::Slicer,
            enabled: true,
            depth: 128,
            division: BeatDivision::from_ratio(1, 8).expect("eighth beat"),
            ..Default::default()
        };
        // Both decks run at 120 BPM. A's first transient is just behind the
        // seek position. B's earlier anchor puts the seek in its closed half.
        for (id, (frame, stereo)) in [(4_000, [4096, 0]), (2_610, [0, 4096])]
            .into_iter()
            .enumerate()
        {
            let tempo = DetectedTempo::fixed(NonZeroU16::new(1200).expect("tempo"), Some(frame));
            let clip = fixture(&[stereo; 5_000]);
            for command in [
                Command::Deck(id, Transport::Load(clip, Some(Arc::new(tempo)))),
                Command::Fx(id, settings),
                Command::Deck(id, Transport::Seek(4_010)),
                Command::Deck(id, Transport::TogglePlayback),
            ] {
                graph.apply(command, &shared);
            }
        }
        assert_eq!(
            render_block(&mut graph, &shared).last(),
            Some(&[4096 << 7, 0])
        );
        graph.apply(Command::InstantDouble(0), &shared);
        graph.apply(Command::Fade(128), &shared);
        // The destination now plays A's clip, with A's open half-cycle.
        assert_eq!(render_block(&mut graph, &shared), [[4096 << 8, 0]; FRAMES]);
    }

    #[test]
    fn switching_off_a_ringing_echo_finishes_its_bypass_fade() {
        use core::num::NonZeroU16;
        use wavegraph_fx::BeatDivision;

        let mut storage = Default::default();
        let mut graph = Graph::new(&mut storage);
        let shared = Shared::default();
        let tempo = DetectedTempo::fixed(NonZeroU16::new(1250).expect("tempo"), None);
        let clip = fixture(&[[4096, 0]; 2 * FRAMES]);
        let settings = FxSettings {
            enabled: true,
            depth: 128,
            division: BeatDivision::from_ratio(1, 16).expect("sixteenth beat"),
            ..Default::default()
        };
        graph.apply(Command::Fade(0), &shared);
        graph.apply(
            Command::Deck(0, Transport::Load(clip, Some(Arc::new(tempo)))),
            &shared,
        );
        graph.apply(Command::Fx(0, settings), &shared);
        graph.apply(Command::Deck(0, Transport::TogglePlayback), &shared);

        // The first repeat begins at frame 1323, over a thousand frames
        // after EOF. Bypass it while its level is still constant.
        for _ in 0..(1323 / FRAMES) {
            render_block(&mut graph, &shared);
        }
        let ringing = render_block(&mut graph, &shared);
        assert_eq!(ringing.last(), Some(&[4096 << 8, 0]));
        graph.apply(
            Command::Fx(
                0,
                FxSettings {
                    enabled: false,
                    ..settings
                },
            ),
            &shared,
        );
        let release = render_block(&mut graph, &shared);
        assert!(release[0][0] > 0);
        assert_eq!(release.last(), Some(&[0, 0]));
        assert_eq!(graph.decks[0].tail_frame, None);
    }

    #[test]
    fn doubles_resume_together_after_starvation_without_rebinding() {
        let (mut writer, clip) = Clip::channel();
        writer
            .append(pack(&[[100, -40]; CHUNK_FRAMES]))
            .expect("publish PCM");
        let state = Shared::default();
        let mut storage = Default::default();
        let mut graph = Graph::new(&mut storage);
        for cmd in [
            Command::Deck(0, Transport::Load(clip.clone(), None)),
            Command::Deck(0, Transport::Seek(CHUNK_FRAMES - 3)),
            Command::Deck(0, Transport::TogglePlayback),
            Command::InstantDouble(0),
        ] {
            graph.apply(cmd, &state);
        }
        let patch = compile_decks().expect("compile decks");
        let program = Program::decode(&patch.bytecode).expect("valid patch");
        graph.with_renderer(&state, &program, patch.outputs, |render| {
            let mut block = [[0; 2]; FRAMES];
            render(&mut block);
            assert_eq!(block[..3], [[100 << 8, -40 << 8]; 3]);
            assert!(block[3..].iter().all(|s| *s == [0; 2]));
            render(&mut block);
            assert_eq!(block, [[0; 2]; FRAMES]);
            assert!(
                state
                    .positions
                    .iter()
                    .all(|p| p.load(Ordering::Relaxed) == (CHUNK_FRAMES as u64) << 1 | 1)
            );

            writer.append(pack(&[[80, -20]; 7])).expect("publish PCM");
            drop(writer);
            render(&mut block);
            assert_eq!(block[..7], [[80 << 8, -20 << 8]; 7]);
            assert!(block[7..].iter().all(|s| *s == [0; 2]));
        });
        assert!(
            graph
                .decks
                .iter()
                .all(|d| !d.playing && d.frame == CHUNK_FRAMES + 7)
        );

        graph.apply(Command::Deck(0, Transport::Seek(CHUNK_FRAMES - 3)), &state);
        graph.apply(Command::Deck(0, Transport::TogglePlayback), &state);
        graph.apply(Command::Fade(0), &state);
        let joined = render_block(&mut graph, &state);
        assert_eq!(joined[..3], [[100 << 8, -40 << 8]; 3]);
        assert_eq!(joined[3..10], [[80 << 8, -20 << 8]; 7]);
        assert!(joined[10..].iter().all(|s| *s == [0; 2]));
    }

    #[test]
    fn unavailable_seek_preserves_intent_until_paused_or_finished() {
        let state = Shared::default();
        let mut storage = Default::default();
        let mut graph = Graph::new(&mut storage);
        let (mut writer, clip) = Clip::channel();
        graph.apply(
            Command::Deck(0, Transport::Load(clip.clone(), None)),
            &state,
        );
        graph.apply(Command::Deck(0, Transport::TogglePlayback), &state);
        graph.apply(Command::Deck(0, Transport::Seek(CHUNK_FRAMES + 4)), &state);
        assert_eq!(render_block(&mut graph, &state), [[0; 2]; FRAMES]);
        assert!(graph.decks[0].playing);
        assert_eq!(graph.decks[0].frame, CHUNK_FRAMES + 4);
        graph.apply(Command::Deck(0, Transport::TogglePlayback), &state);
        writer
            .append(pack(&[[10, -4]; CHUNK_FRAMES]))
            .expect("publish PCM");
        writer.append(pack(&[[20, -8]; 10])).expect("publish PCM");
        assert_eq!(render_block(&mut graph, &state), [[0; 2]; FRAMES]);
        graph.apply(Command::Deck(0, Transport::TogglePlayback), &state);
        graph.apply(Command::Fade(0), &state);
        let resumed = render_block(&mut graph, &state);
        assert_eq!(resumed[..6], [[20 << 8, -8 << 8]; 6]);
        assert!(resumed[6..].iter().all(|s| *s == [0; 2]));
        graph.apply(Command::Deck(0, Transport::Seek(CHUNK_FRAMES * 8)), &state);
        drop(writer);
        assert_eq!(render_block(&mut graph, &state), [[0; 2]; FRAMES]);
        assert_eq!(graph.decks[0].frame, CHUNK_FRAMES + 10);
        assert!(!graph.decks[0].playing);
    }

    #[test]
    fn independent_decks_seek_rebind_and_mix_on_the_real_patch() {
        let state = Shared::default();
        let render = |g: &mut Graph<'_>| render_block(g, &state);
        let mut storage = Default::default();
        let mut graph = Graph::new(&mut storage);
        let samples_a = (0..256).map(|i| [i, -i]).collect();
        let samples_b = vec![[1000, 2000]; 400];
        for (id, pcm) in [samples_a, samples_b].into_iter().enumerate() {
            graph.apply(
                Command::Deck(id, Transport::Load(fixture(&pcm), None)),
                &state,
            );
            graph.apply(Command::Deck(id, Transport::TogglePlayback), &state);
        }
        let first = render(&mut graph);
        assert_eq!(first[0], [500 << 8, 1000 << 8]);
        assert_eq!(first[2], [501 << 8, 999 << 8]);
        assert_eq!(graph.decks[0].frame, FRAMES);
        graph.apply(Command::Deck(1, Transport::TogglePlayback), &state);
        graph.apply(Command::Deck(0, Transport::Seek(255)), &state);
        graph.apply(Command::Fade(0), &state);
        let end = render(&mut graph);
        assert_eq!(end[0], [255 << 8, -255 << 8]);
        assert!(end[1..].iter().all(|v| *v == [0, 0]));
        assert!(!graph.decks[0].playing);
        assert_eq!(graph.decks[0].frame, 256);
        assert_eq!(graph.decks[1].frame, FRAMES);
        graph.apply(Command::Deck(0, Transport::TogglePlayback), &state); // restart at EOF
        graph.apply(Command::Deck(1, Transport::TogglePlayback), &state); // resume at 128
        graph.apply(Command::Fade(128), &state);
        assert_eq!(render(&mut graph)[0], [1000 << 8, 2000 << 8]);
        assert_eq!(graph.decks[0].frame, FRAMES);
        assert_eq!(graph.decks[1].frame, 2 * FRAMES);
        graph.apply(Command::Deck(1, Transport::TogglePlayback), &state);
        assert_eq!(graph.decks[1].frame, 2 * FRAMES);
        assert!(!graph.decks[1].playing);
        graph.apply(Command::Deck(1, Transport::TogglePlayback), &state);
        assert!(graph.decks[1].playing);
        graph.apply(Command::Deck(1, Transport::TogglePlayback), &state);
        assert!(!graph.decks[1].playing);
        assert!(graph.decks[0].playing);
        graph.apply(
            Command::Deck(0, Transport::Load(Arc::default(), None)),
            &state,
        );
        assert!(!graph.decks[0].playing);
        assert_eq!(render(&mut graph)[0], [0, 0]);
    }

    #[test]
    fn playing_double_shares_pcm_and_renders_the_same_next_sample() {
        let mut storage = Default::default();
        let mut graph = Graph::new(&mut storage);
        let state = Shared::default();
        let ramp: Vec<_> = (0..1024).map(|n| [n, -n]).collect();
        let source = fixture(&ramp);
        let previous = fixture(&[[5000, 3000]; 1024]);
        for command in [
            Command::Deck(0, Transport::Load(source.clone(), None)),
            Command::Deck(1, Transport::Load(previous, None)),
            Command::Deck(0, Transport::TogglePlayback),
            Command::Deck(1, Transport::TogglePlayback),
        ] {
            graph.apply(command, &state);
        }
        render_block(&mut graph, &state);

        // The seek is queued ahead of the double without a render in between.
        graph.apply(Command::Deck(0, Transport::Seek(501)), &state);
        graph.apply(Command::InstantDouble(0), &state);
        assert!(graph.decks.iter().all(|d| Arc::ptr_eq(&d.pcm, &source)));
        for position in &state.positions {
            assert_eq!(position.load(Ordering::Relaxed), 501 << 1 | 1);
        }
        let block = render_block(&mut graph, &state);
        for (sample, stereo) in (501_i32..).zip(block) {
            assert_eq!(stereo, [sample << 8, -sample << 8]);
        }
        assert!(
            graph
                .decks
                .iter()
                .all(|d| d.playing && d.frame == 501 + FRAMES)
        );

        graph.apply(Command::Deck(1, Transport::Seek(32)), &state);
        assert_eq!(graph.decks[0].frame, 501 + FRAMES);
        assert_eq!(graph.decks[1].frame, 32);
        graph.apply(Command::Deck(1, Transport::TogglePlayback), &state);
        graph.apply(Command::Fade(0), &state);
        let next = i32::try_from(501 + FRAMES).expect("fixture index fits i32");
        assert_eq!(render_block(&mut graph, &state)[0], [next << 8, -next << 8]);
        assert!(graph.decks[0].playing);
        assert!(!graph.decks[1].playing);
        assert_eq!(graph.decks[1].frame, 32);
        graph.apply(Command::Deck(1, Transport::TogglePlayback), &state);
        graph.apply(Command::Fade(128), &state);
        assert_eq!(render_block(&mut graph, &state)[0], [32 << 8, -32 << 8]);
    }

    #[test]
    fn paused_double_in_either_direction_preserves_pause_and_zero() {
        let mut storage = Default::default();
        let mut graph = Graph::new(&mut storage);
        let state = Shared::default();
        let source = fixture(&[[1, 2]; 800]);
        for command in [
            Command::Deck(1, Transport::Load(source.clone(), None)),
            Command::Deck(1, Transport::TogglePlayback),
            Command::Deck(1, Transport::Seek(313)),
            Command::InstantDouble(0), // Empty source leaves the target playing.
        ] {
            graph.apply(command, &state);
        }
        assert!(graph.decks[1].playing);
        assert_eq!(graph.decks[1].frame, 313);
        graph.apply(Command::Deck(1, Transport::TogglePlayback), &state);
        graph.apply(Command::InstantDouble(1), &state);
        assert_eq!(render_block(&mut graph, &state), [[0; 2]; FRAMES]);
        assert!(graph.decks.iter().all(|d| !d.playing && d.frame == 313));
        assert_eq!(state.positions[0].load(Ordering::Relaxed), 313 << 1);

        graph.apply(Command::Deck(0, Transport::Seek(0)), &state);
        graph.apply(Command::InstantDouble(0), &state);
        assert!(graph.decks.iter().all(|d| !d.playing && d.frame == 0));
        assert_eq!(state.positions[1].load(Ordering::Relaxed), 0);
        graph.apply(
            Command::Deck(0, Transport::Load(Arc::default(), None)),
            &state,
        );
        assert!(Arc::ptr_eq(&graph.decks[1].pcm, &source));
        graph.apply(Command::Deck(1, Transport::TogglePlayback), &state);
        graph.apply(Command::Fade(128), &state);
        assert_eq!(render_block(&mut graph, &state)[0], [1 << 8, 2 << 8]);
    }
}
