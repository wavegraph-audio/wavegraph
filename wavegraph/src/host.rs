//! Embed the DSP worker in an application with or without an existing event loop.
use crate::{
    CompiledPatch, Editor, Graph, MidiCommand, Pattern, PatternBank, PatternClip, Playback, Rpc,
    TrackBank,
    editor::{Command, EditorBank, EditorSetup, Monitor},
    engine,
    telemetry::{DynamicsTap, Frame, PeakLevel, Plan, SignalTap, TapBlock},
};
use alloc::sync::Arc;
use core::{future::Future, time::Duration};
use std::{io, sync::mpsc as std_mpsc, thread, time::Instant};
use tokio::{
    runtime::{Builder, Handle},
    sync::{Notify, mpsc, watch},
    time,
};
use wavegraph_audio::{Block, FRAMES};

/// Output that paces the sample clock.
///
/// The DSP worker renders blocks of 128 stereo Q23 frames at
/// [`SAMPLE_RATE`](crate::SAMPLE_RATE). Its PCM queue holds two blocks. When
/// the output stalls, the host keeps the pending block and the worker waits
/// once the queue fills. Sequencer events have sample offsets within a block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputMode {
    /// Follow the default playback device on macOS, 64-bit Linux or Windows.
    /// [`wavegraph-audio`](https://docs.rs/wavegraph-audio/) converts PCM
    /// to the device's sample rate and format.
    Device,
    /// Discard PCM blocks at playback speed using a Tokio timer. To validate
    /// a graph without running the sample clock, use [`crate::check`].
    Headless,
}

/// Cloneable control endpoint for one bound DSP graph.
///
/// Obtain a handle from [`Host::control`] or [`Session::control`]. Use
/// [`Self::graph`] to discover node aliases and their MIDI channels, then
/// [`Self::send`] to play a note, change a parameter, or control transport.
/// [`MidiCommand::Stop`] stops the sequencer. [`Self::request_shutdown`]
/// ends the session and releases its output.
#[derive(Clone, Debug)]
pub struct Control {
    #[cfg(feature = "phrases")]
    pub(crate) submissions: crate::live::Submissions,
    pub(crate) graph: Arc<Graph>,
    pub(crate) catalog: crate::InstrumentCatalog,
    pub(crate) commands: mpsc::Sender<Command>,
    pub(crate) accepted: watch::Receiver<Applied>,
    pub(crate) shutdown: Arc<Notify>,
}

impl Control {
    /// Request graceful termination of this session, including audio and the DSP worker.
    pub fn request_shutdown(&self) {
        // There is one run_until waiter. Keep a permit for requests sent at startup.
        self.shutdown.notify_one();
    }

    /// The graph bound by the DSP worker, available before output starts.
    #[must_use]
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// Try to queue a performance command without waiting for the audio thread.
    ///
    /// The DSP applies queued commands at a render-block boundary. Channel
    /// messages reach every node assigned to that channel. [`MidiCommand::Play`]
    /// restarts the sequences at step one.
    ///
    /// # Errors
    /// Returns [`InvalidInput`](io::ErrorKind::InvalidInput) for invalid MIDI
    /// data, [`WouldBlock`](io::ErrorKind::WouldBlock) when the queue is full,
    /// or [`BrokenPipe`](io::ErrorKind::BrokenPipe) after the session ends.
    pub fn send(&self, command: MidiCommand) -> io::Result<()> {
        let valid = match command {
            MidiCommand::NoteOn { note, velocity, .. } => {
                note < 128 && (1..128).contains(&velocity)
            }
            MidiCommand::NoteOff { note, .. } => note < 128,
            MidiCommand::ControlChange {
                controller, value, ..
            } => controller < 128 && value < 128,
            _ => true,
        };
        if !valid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid MIDI data",
            ));
        }
        self.enqueue(Command::Midi(command))
    }

    pub(crate) fn enqueue(&self, command: Command) -> io::Result<()> {
        self.commands
            .try_send(command)
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => io::ErrorKind::WouldBlock.into(),
                mpsc::error::TrySendError::Closed(_) => io::ErrorKind::BrokenPipe.into(),
            })
    }

    /// Decode a chosen recording on a worker and queue playback on a stereo
    /// `media` node once its first page is available. Existing audio continues
    /// while the file is opening. Dropping this future cancels a pending load.
    ///
    /// # Errors
    /// Reports an invalid node, file or decoder failure, or an unavailable DSP.
    #[cfg(feature = "media-player")]
    pub async fn play_media(
        &self,
        node: u8,
        source: wavegraph_media::TrackSource,
    ) -> io::Result<()> {
        use wavegraph_media::{Load, LoadEvent};
        if !self
            .graph()
            .nodes
            .iter()
            .any(|n| n.id == node && n.kind == "media")
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a media node",
            ));
        }
        let (ready, wait) = tokio::sync::oneshot::channel();
        let mut ready = Some(ready);
        let load = Load::start(source, false, move |event| {
            if matches!(event, LoadEvent::PageReady | LoadEvent::Finished)
                && let Some(ready) = ready.take()
            {
                let _ = ready.send(());
            }
        })?;
        wait.await.map_err(io::Error::other)?;
        if load.ready().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                load.error().unwrap_or("empty recording").to_owned(),
            ));
        }
        self.enqueue(Command::PlayMedia(
            node,
            crate::media_player::Recording(load),
        ))
    }

    /// Create a protocol endpoint for streams supplied by the application.
    ///
    /// [`Self::graph`] is available immediately. Remote graph queries return
    /// `NotReady` until the output accepts the first rendered block.
    ///
    /// # Errors
    /// Returns an error if this graph exceeds the wire protocol's limits.
    pub fn rpc(&self) -> io::Result<Rpc> {
        Rpc::new(self.clone())
    }
}

#[derive(Debug)]
pub(crate) struct Rendered {
    #[cfg(feature = "phrases")]
    loops: Vec<crate::live::LoopStatus>,
    pub(crate) samples: Block,
    playback: Playback,
    taps: Vec<TapBlock>,
    recycle: std_mpsc::SyncSender<Frame>,
}

impl Drop for Rendered {
    fn drop(&mut self) {
        // The receiver may already have stopped. Never block output or
        // shutdown while returning preallocated telemetry storage.
        let _ = self.recycle.try_send(Frame {
            #[cfg(feature = "phrases")]
            loops: core::mem::take(&mut self.loops),
            measurements: core::mem::take(&mut self.playback.measurements),
            taps: core::mem::take(&mut self.taps),
            controls: core::mem::take(&mut self.playback.controls),
        });
    }
}

/// Native state at the end of the most recently submitted block. The clock
/// identifies that block's first sample. A queued render is never observable.
#[derive(Debug, Default)]
pub(crate) struct Applied {
    #[cfg(feature = "phrases")]
    pub(crate) loops: Vec<crate::live::LoopStatus>,
    pub(crate) frame: Option<u64>,
    pub(crate) controls: Vec<(u8, wavegraph_instrument::Snapshot)>,
}

#[derive(Debug)]
pub(crate) struct Publisher {
    #[cfg(feature = "hardware")]
    recording: Option<wavegraph_media::record::Tap<FRAMES>>,
    accepted: watch::Sender<Applied>,
    monitor: Option<Box<Monitor>>,
}

impl Publisher {
    pub(crate) fn submit(&mut self, block: &Rendered) {
        #[cfg(feature = "hardware")]
        if let Some(tap) = &mut self.recording {
            tap.submit(&block.samples);
        }
        // Publish on the output service task, outside the DSP worker and
        // device callback. The block owns the same observations as the UI.
        self.accepted.send_modify(|applied| {
            applied.frame = Some(applied.frame.map_or(0, |n| n.wrapping_add(FRAMES as u64)));
            #[cfg(feature = "phrases")]
            applied.loops.clone_from(&block.loops);
            for ((_, to), (_, from)) in applied.controls.iter_mut().zip(&block.playback.controls) {
                to.clone_from(from);
            }
        });
        if let Some(monitor) = &mut self.monitor {
            monitor.submit(&block.playback, &block.samples, &block.taps);
        }
    }
}

#[derive(Default)]
struct Pull {
    #[cfg(feature = "hardware")]
    input: Option<Block>,
}

/// A bound graph ready to run on the caller's Tokio runtime.
///
/// Creating a session starts its DSP thread. [`Self::render_block`] advances
/// its sample clock one block at a time. [`Self::run_until`] hands the clock
/// to the output and lets the DSP render ahead. Dropping the session joins
/// the DSP thread. Use [`Host`] when the application needs WaveGraph to own
/// the runtime.
///
/// # Example
///
/// Run the factory rack headlessly for 50 ms on the calling runtime. A GUI
/// can supply its window-close future in place of the timer.
///
/// ```
/// use std::{io, time::Duration};
/// use wavegraph::{OutputMode, RACK_3389, Session, compile};
///
/// #[tokio::main(flavor = "current_thread")]
/// async fn main() -> io::Result<()> {
///     let session = Session::new(compile(RACK_3389)?, 122, OutputMode::Headless)?;
///     session.run_until(async {
///         tokio::time::sleep(Duration::from_millis(50)).await;
///         Ok(())
///     }).await
/// }
/// ```
#[derive(Debug)]
pub struct Session {
    mode: OutputMode,
    control: Control,
    render_requests: Option<std_mpsc::SyncSender<Pull>>,
    blocks: mpsc::Receiver<Rendered>,
    publisher: Publisher,
    dsp: Option<thread::JoinHandle<io::Result<()>>>,
}

impl Session {
    /// Bind a [compiled patch](crate::compile) to native processors at 30–300 BPM.
    /// The sequencer starts on the first block.
    ///
    /// # Errors
    /// Returns an error for invalid patch options, tempo or thread creation.
    pub fn new(patch: CompiledPatch, bpm: u16, mode: OutputMode) -> io::Result<Self> {
        Self::bind(
            engine::PreparedPatch::new(patch)?,
            bpm,
            mode,
            None,
            Vec::new(),
        )
        .map(|(session, _)| session)
    }

    /// Bind a stopped graph and enable live pattern editing and submitted-audio monitoring.
    /// Call [`Editor::toggle_transport`] to play it from the first step.
    ///
    /// # Errors
    /// Returns the same binding and worker errors as [`Self::new`].
    pub fn with_editor(
        patch: CompiledPatch,
        bpm: u16,
        mode: OutputMode,
    ) -> io::Result<(Self, Editor)> {
        Self::with_pattern_banks(patch, bpm, mode, Vec::new())
    }

    /// Bind a stopped editor with timed clip banks for its instruments. Slot zero
    /// replaces the source pattern. Banks can be selected before the first Play.
    ///
    /// # Errors
    /// Reports invalid or duplicate bank assignments, invalid clips, and the
    /// binding errors of [`Self::with_editor`].
    pub fn with_pattern_banks(
        patch: CompiledPatch,
        bpm: u16,
        mode: OutputMode,
        banks: Vec<PatternBank>,
    ) -> io::Result<(Self, Editor)> {
        Self::with_pattern_banks_and_taps(patch, bpm, mode, banks, Vec::new())
    }

    /// Bind an editor with additional native signal port observations.
    /// The main output, every mixer input, and native dynamics readings are
    /// observed by default. Additional taps use node IDs in compiled patch order.
    /// Taps remain fixed for the lifetime of the bound graph.
    ///
    /// # Errors
    /// Returns invalid signal addresses or the same errors as
    /// [`Self::with_pattern_banks`].
    pub fn with_pattern_banks_and_taps(
        patch: CompiledPatch,
        bpm: u16,
        mode: OutputMode,
        banks: Vec<PatternBank>,
        additional: Vec<SignalTap>,
    ) -> io::Result<(Self, Editor)> {
        let patch = engine::PreparedPatch::new(patch)?;
        let mut assigned = Vec::with_capacity(banks.len());
        for bank in banks {
            let id = patch
                .compiled
                .nodes
                .iter()
                .position(|n| n.alias == bank.alias)
                .and_then(|id| u8::try_from(id).ok())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "unknown bank instrument")
                })?;
            assigned.push((id, bank.clips));
        }
        Self::with_banks(patch, bpm, mode, assigned, additional)
    }

    /// Bind factory clips to musical tracks using the patch's track declarations.
    ///
    /// # Errors
    /// Returns an error for unknown tracks, duplicate banks, invalid clips, or a binding failure.
    pub fn with_track_banks(
        patch: CompiledPatch,
        bpm: u16,
        mode: OutputMode,
        banks: Vec<TrackBank>,
    ) -> io::Result<(Self, Editor)> {
        Self::with_catalog(crate::BUILTINS, patch, bpm, mode, banks, Vec::new())
    }

    /// Bind the caller's instrument inventory, stable track banks, and saved sounds.
    ///
    /// # Errors
    /// Reports invalid or duplicate assignments, unknown kinds, corrupt sounds, or binding failures.
    pub fn with_catalog(
        catalog: crate::InstrumentCatalog,
        patch: CompiledPatch,
        bpm: u16,
        mode: OutputMode,
        banks: Vec<TrackBank>,
        sounds: Vec<crate::SavedInstrument>,
    ) -> io::Result<(Self, Editor)> {
        let patch = engine::PreparedPatch::with_catalog(patch, catalog, sounds)?;
        let mut assigned = Vec::with_capacity(banks.len());
        for bank in banks {
            let binding = patch
                .tracks
                .iter()
                .find(|t| t.id == bank.track)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unknown bank track"))?;
            assigned.push((binding.voice, bank.clips));
        }
        Self::with_banks(patch, bpm, mode, assigned, Vec::new())
    }

    fn with_banks(
        patch: engine::PreparedPatch,
        bpm: u16,
        mode: OutputMode,
        clips: Vec<(u8, Vec<PatternClip>)>,
        additional: Vec<SignalTap>,
    ) -> io::Result<(Self, Editor)> {
        let invalid = |why| io::Error::new(io::ErrorKind::InvalidInput, why);
        let catalog = patch.catalog;
        let nodes = patch.compiled.nodes.clone();
        let mut snapshots = Vec::new();
        for &(id, ref slots) in &clips {
            let node = nodes
                .get(usize::from(id))
                .ok_or_else(|| invalid("unknown bank instrument"))?;
            let definition = catalog
                .find(&node.kind)
                .ok_or_else(|| invalid("unknown bank instrument"))?;
            if snapshots.iter().any(|bank: &EditorBank| bank.node == id)
                || !(1..=256).contains(&slots.len())
            {
                return Err(invalid(
                    "a bank must be unique and have between 1 and 256 slots",
                ));
            }
            let mut patterns = Vec::with_capacity(slots.len());
            for clip in slots {
                clip.validate(definition.notes)?;
                patterns.push(Pattern {
                    node: id,
                    alias: node.alias.clone(),
                    kind: node.kind.clone(),
                    steps: clip.steps.clone(),
                    slide: clip.slide.clone(),
                });
            }
            snapshots.push(EditorBank {
                shuffle: false,
                node: id,
                originals: (0..patterns.len())
                    .map(|i| u8::try_from(i).expect("validated slot"))
                    .collect(),
                loop_steps: patterns
                    .iter()
                    .map(|p| u8::try_from(p.steps.len()).expect("validated clip length"))
                    .collect(),
                slots: patterns,
                selected: 0,
            });
        }
        let (mut session, setup) = Self::bind(patch, bpm, mode, Some(clips), additional)?;
        let (editor, monitor) = Editor::new(
            session.control.clone(),
            catalog,
            setup,
            bpm,
            nodes,
            snapshots,
        );
        session.publisher.monitor = Some(Box::new(monitor));
        Ok((session, editor))
    }

    fn bind(
        patch: engine::PreparedPatch,
        bpm: u16,
        mode: OutputMode,
        editor_banks: Option<Vec<(u8, Vec<PatternClip>)>>,
        additional: Vec<SignalTap>,
    ) -> io::Result<(Self, EditorSetup)> {
        let (commands, mut events) = mpsc::channel(engine::MAX_COMMANDS);
        let catalog = patch.catalog;
        const QUEUED: usize = 2;
        // Two queued blocks, one pending output, and one producer-owned block.
        const IN_FLIGHT: usize = 4;
        let (pcm, blocks) = mpsc::channel(QUEUED);
        let (render_requests, requests) = std_mpsc::sync_channel::<Pull>(1);
        let (ready, startup) = std_mpsc::sync_channel(1);
        let dsp = thread::Builder::new()
            .name("wavegraph-dsp".into())
            .spawn(move || {
                let editing = editor_banks.is_some();
                engine::with_renderer_observed(patch, bpm, editing, |renderer, graph| {
                    renderer.install_banks(editor_banks.unwrap_or_default(), &graph)?;
                    let patterns = if editing {
                        renderer.patterns()
                    } else {
                        Vec::new()
                    };
                    let plan = editing
                        .then(|| Plan::new(&graph, &additional))
                        .transpose()?;
                    let (recycle, pool) = std_mpsc::sync_channel(IN_FLIGHT);
                    for _ in 0..IN_FLIGHT {
                        let frame = match &plan {
                            Some(plan) => renderer.observation_buffer(plan),
                            None => Frame {
                                controls: renderer.instrument_controls().collect(),
                                ..Frame::default()
                            },
                        };
                        #[cfg(feature = "phrases")]
                        let frame = Frame {
                            loops: Vec::with_capacity(graph.nodes.len()),
                            ..frame
                        };
                        recycle.try_send(frame).expect("empty telemetry pool");
                    }
                    let setup = EditorSetup {
                        tracks: core::mem::take(&mut renderer.bindings),
                        patterns,
                        taps: plan.as_ref().map_or_else(Vec::new, Plan::taps),
                        controls: renderer.instrument_controls().collect(),
                        effect_settings: core::mem::take(&mut renderer.effect_settings),
                    };
                    if ready.send((graph, setup)).is_err() {
                        return Ok(());
                    }
                    // A player session requests Play on its first block.
                    // An editor keeps the output warm with the sequencer stopped.
                    let mut start = (!editing).then_some(Command::Midi(MidiCommand::Play));

                    // Each offline pull advances exactly one block. When live output
                    // takes over, the request sender closes and the PCM queue paces
                    // the worker. Both paths use the same renderer and voice state.
                    for _request in requests
                        .iter()
                        .chain(core::iter::repeat_with(Pull::default))
                    {
                        if pcm.is_closed() {
                            break;
                        }
                        #[cfg(feature = "hardware")]
                        if let Some(input) = &renderer.input {
                            input.set(_request.input);
                        }

                        let commands = core::iter::from_fn(|| events.try_recv().ok())
                            .take(engine::MAX_COMMANDS);
                        let mut samples = [[0; 2]; FRAMES];
                        renderer.render_commands(
                            start.take().into_iter().chain(commands),
                            &mut samples,
                        )?;
                        let mut frame = pool
                            .try_recv()
                            .map_err(|_| io::Error::other("telemetry buffer pool exhausted"))?;
                        #[cfg(feature = "phrases")]
                        renderer.capture_loops(&mut frame.loops);
                        let playback = if let Some(plan) = &plan {
                            renderer.measure(plan, &samples, &mut frame);
                            let measurements = frame.measurements;
                            let peaks = match measurements.peak(SignalTap::Main) {
                                Some(PeakLevel::Stereo(peaks)) => peaks,
                                _ => [0.; 2],
                            };
                            let mixer_peaks = [0, 1, 2, 3].map(|port| {
                                plan.first_mixer
                                    .and_then(|node| {
                                        measurements.peak(SignalTap::Inlet { node, port })
                                    })
                                    .map_or(0., PeakLevel::maximum)
                            });
                            let master_reduction = plan
                                .first_master
                                .and_then(|node| measurements.reduction(DynamicsTap::Master(node)))
                                .map_or(0., |r| r.0);
                            Playback {
                                checkpoint: renderer.checkpoint,
                                step: renderer.playhead(),
                                paused_step: renderer.paused_step(),
                                slots: renderer.slot_positions(),
                                arrangement: renderer.arrangement_playback(),
                                take_events: renderer.take_events(),
                                mixer_peaks,
                                master_reduction,
                                peaks,
                                measurements,
                                controls: frame.controls,
                            }
                        } else {
                            renderer.capture_controls(&mut frame);
                            Playback {
                                controls: frame.controls,
                                ..Playback::default()
                            }
                        };
                        if pcm
                            .blocking_send(Rendered {
                                #[cfg(feature = "phrases")]
                                loops: frame.loops,
                                samples,
                                playback,
                                taps: frame.taps,
                                recycle: recycle.clone(),
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(())
                })
            })?;
        let (graph, setup) = match startup.recv() {
            Ok(bound) => bound,
            Err(_) => {
                join(dsp)?;
                return Err(io::Error::other("DSP exited before binding the graph"));
            }
        };
        let (publisher, accepted) = watch::channel(Applied {
            #[cfg(feature = "phrases")]
            loops: Vec::with_capacity(graph.nodes.len()),
            frame: None,
            controls: setup.controls.clone(),
        });
        let control = Control {
            #[cfg(feature = "phrases")]
            submissions: Default::default(),
            graph: Arc::new(graph),
            catalog,
            commands,
            accepted,
            shutdown: Arc::default(),
        };
        Ok((
            Self {
                mode,
                control,
                render_requests: Some(render_requests),
                blocks,
                publisher: Publisher {
                    #[cfg(feature = "hardware")]
                    recording: None,
                    accepted: publisher,
                    monitor: None,
                },
                dsp: Some(dsp),
            },
            setup,
        ))
    }

    /// In-process commands and optional RPC for this session.
    #[must_use]
    pub fn control(&self) -> &Control {
        &self.control
    }

    /// Pull one stereo Q23 block without a device or wall-clock timer.
    /// Commands queued before the call take effect at this block boundary.
    /// Between calls the sample clock holds, including free-running oscillator
    /// phases. When an editor is attached, the call publishes the same feedback
    /// as device output and the flag reports whether the sequencer is running.
    /// Call from a blocking thread.
    ///
    /// # Errors
    /// Returns the worker's error if rendering has stopped.
    pub fn render_block(&mut self) -> io::Result<(Block, bool)> {
        if let Some(requests) = &self.render_requests {
            // A closed request channel also closes the PCM stream. Read it
            // below so a rendering error is recovered from the worker.
            let _ = requests.send(Pull::default());
        }

        let Some(block) = self.blocks.blocking_recv() else {
            self.close()?;
            return Err(io::Error::other("DSP stopped during offline rendering"));
        };
        self.publisher.submit(&block);
        Ok((block.samples, block.playback.step.is_some()))
    }

    /// Tap submitted stereo master blocks for a recorder.
    #[cfg(feature = "hardware")]
    pub fn set_recording_tap(&mut self, tap: wavegraph_media::record::Tap<FRAMES>) {
        self.publisher.recording = Some(tap);
    }

    /// Pace the graph from the interface input and send the result to the
    /// master tap. Monitor directly at the interface to avoid a feedback loop.
    /// An independent output clock could consume samples faster than the ADC
    /// supplies them, or let a slow output silently overflow the input queue.
    ///
    /// # Errors
    /// Reports missing external nodes, stalled input, capture and DSP errors.
    #[cfg(feature = "hardware")]
    pub async fn run_input_until(
        mut self,
        mut input: impl wavegraph_audio::Capture<Error = io::Error>,
        shutdown: impl Future<Output = io::Result<()>>,
    ) -> io::Result<()> {
        if !self
            .control
            .graph
            .nodes
            .iter()
            .any(|n| n.kind == "external")
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "missing external node",
            ));
        }
        let requests = self
            .render_requests
            .as_ref()
            .ok_or(io::ErrorKind::BrokenPipe)?;
        let capture = async {
            let mut block = [[0; 2]; FRAMES];
            let mut last = Instant::now();
            loop {
                if !input.read(&mut block)? {
                    if last.elapsed() >= Duration::from_secs(2) {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "audio input stalled",
                        ));
                    }
                    time::sleep(Duration::from_micros(500)).await;
                    continue;
                }
                last = Instant::now();
                requests
                    .try_send(Pull { input: Some(block) })
                    .map_err(|_| io::ErrorKind::BrokenPipe)?;
                let rendered = self.blocks.recv().await.ok_or(io::ErrorKind::BrokenPipe)?;
                self.publisher.submit(&rendered);
            }
        };
        let result = tokio::select! {
            result = capture => result,
            result = shutdown => result,
            () = self.control.shutdown.notified() => Ok(()),
        };
        self.close()?;
        result
    }

    /// Service audio on the current Tokio runtime until shutdown completes.
    /// Enable the runtime's time and I/O drivers before calling. Cancelling
    /// this future also closes the output queue and joins the DSP worker.
    ///
    /// # Errors
    /// Reports DSP, audio and application-supplied shutdown errors.
    pub async fn run_until(
        mut self,
        shutdown: impl Future<Output = io::Result<()>>,
    ) -> io::Result<()> {
        self.start_render_ahead();
        let result = tokio::select! {
            result = output(self.mode, &mut self.blocks, &mut self.publisher) => result,
            result = shutdown => result,
            () = self.control.shutdown.notified() => Ok(()),
        };
        self.close()?;
        result
    }

    fn start_render_ahead(&mut self) {
        drop(self.render_requests.take());
    }

    fn close(&mut self) -> io::Result<()> {
        // Wake a worker blocked on a PCM send or waiting for an offline pull.
        self.blocks.close();
        drop(self.render_requests.take());
        if let Some(worker) = self.dsp.take() {
            join(worker)?;
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// An embedded session with its own Tokio runtime on a dedicated thread.
///
/// Keep the host in a GUI or other synchronous application for as long as
/// playback should continue. [`Self::control`] gives other threads access to
/// the graph and its MIDI queue. Dropping the host requests shutdown. Use
/// [`Self::shutdown`] to join it and retrieve any playback error. To drive
/// audio on a runtime the application already owns, use [`Session`].
///
/// # Example
///
/// Change the first bass line's cutoff on channel 1. Choose
/// [`OutputMode::Device`] to hear the patch on the default output.
///
/// ```
/// use wavegraph::{Channel, Host, MidiCommand, OutputMode, RACK_3389};
///
/// # fn main() -> std::io::Result<()> {
/// let host = Host::start(RACK_3389, 122, OutputMode::Headless)?;
/// host.control().send(MidiCommand::ControlChange {
///     channel: Channel::new(1)?,
///     controller: 74,
///     value: 95,
/// })?;
/// host.shutdown()
/// # }
/// ```
#[derive(Debug)]
pub struct Host {
    runtime: Handle,
    control: Control,
    task: Option<thread::JoinHandle<io::Result<()>>>,
}

impl Host {
    /// Start device or timer output for an already configured session.
    ///
    /// # Errors
    /// Reports runtime or thread startup failures.
    pub fn from_session(session: Session) -> io::Result<Self> {
        Self::start_with(session, |_| Ok(()))
    }

    /// Compile and start a source patch at 30–300 BPM. On return the graph is bound and
    /// accepts commands. Device output can come online later and follows hotplug.
    ///
    /// # Errors
    /// Reports compile, binding and runtime startup errors.
    pub fn start(source: &str, bpm: u16, mode: OutputMode) -> io::Result<Self> {
        Self::start_with(
            Session::new(crate::compile(source)?, bpm, mode)?,
            |_| Ok(()),
        )
    }

    /// Open a stopped session with a pattern editor, playback meters and waveform capture.
    /// The output accepts blocks while the sequencer waits for Play.
    ///
    /// # Errors
    /// Returns the same compile, binding and runtime errors as [`Self::start`].
    pub fn start_with_editor(
        source: &str,
        bpm: u16,
        mode: OutputMode,
    ) -> io::Result<(Self, Editor)> {
        Self::start_with_pattern_banks(source, bpm, mode, Vec::new())
    }

    /// Open an editor with the application's inventory and project instance sounds.
    ///
    /// # Errors
    /// Returns compile, binding, or startup errors from this catalog.
    pub fn start_with_catalog(
        catalog: crate::InstrumentCatalog,
        source: &str,
        bpm: u16,
        mode: OutputMode,
        banks: Vec<TrackBank>,
        sounds: Vec<crate::SavedInstrument>,
    ) -> io::Result<(Self, Editor)> {
        let (session, editor) =
            Session::with_catalog(catalog, catalog.compile(source)?, bpm, mode, banks, sounds)?;
        Ok((Self::start_with(session, |_| Ok(()))?, editor))
    }

    /// Open a stopped rack with an editor and named factory banks installed before playback.
    ///
    /// # Errors
    /// Returns compile, startup and [bank validation](Session::with_pattern_banks) errors.
    pub fn start_with_pattern_banks(
        source: &str,
        bpm: u16,
        mode: OutputMode,
        banks: Vec<PatternBank>,
    ) -> io::Result<(Self, Editor)> {
        Self::start_with_pattern_banks_and_taps(source, bpm, mode, banks, Vec::new())
    }

    /// Open a stopped editor with clip banks addressed by musical track ID.
    ///
    /// # Errors
    /// Returns compile, startup, or [track binding](Session::with_track_banks) errors.
    pub fn start_with_track_banks(
        source: &str,
        bpm: u16,
        mode: OutputMode,
        banks: Vec<TrackBank>,
    ) -> io::Result<(Self, Editor)> {
        let (session, editor) =
            Session::with_track_banks(crate::compile(source)?, bpm, mode, banks)?;
        Ok((Self::start_with(session, |_| Ok(()))?, editor))
    }

    /// Open an editor with additional signal taps, identified by compiled node
    /// ID and signal port ordinal. See [`Session::with_pattern_banks_and_taps`].
    ///
    /// # Errors
    /// Returns compile, startup, bank validation, or invalid signal tap errors.
    pub fn start_with_pattern_banks_and_taps(
        source: &str,
        bpm: u16,
        mode: OutputMode,
        banks: Vec<PatternBank>,
        additional: Vec<SignalTap>,
    ) -> io::Result<(Self, Editor)> {
        let (session, editor) = Session::with_pattern_banks_and_taps(
            crate::compile(source)?,
            bpm,
            mode,
            banks,
            additional,
        )?;
        Ok((Self::start_with(session, |_| Ok(()))?, editor))
    }

    #[cfg(all(feature = "ffi", unix))]
    pub(crate) fn start_unix(
        patch: CompiledPatch,
        bpm: u16,
        mode: OutputMode,
        fd: std::os::fd::OwnedFd,
    ) -> io::Result<Self> {
        use std::{fs::File, os::unix::fs::FileTypeExt as _};

        let invalid_socket = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a connected AF_UNIX stream socket",
            )
        };
        let file = File::from(fd);
        if !file.metadata()?.file_type().is_socket() {
            return Err(invalid_socket());
        }
        let socket = socket2::SockRef::from(&file);
        if socket.r#type()? != socket2::Type::STREAM
            || !socket.peer_addr().is_ok_and(|peer| peer.is_unix())
        {
            return Err(invalid_socket());
        }
        Self::start_with(Session::new(patch, bpm, mode)?, move |control| {
            let rpc = control.rpc()?.with_shutdown();
            let stream = Rpc::unix_stream(file.into())?;
            tokio::spawn(async move {
                if let Err(error) = rpc.serve(stream).await {
                    tracing::warn!(%error, "embedded control connection failed");
                }
            });
            Ok(())
        })
    }

    fn start_with(
        session: Session,
        attach: impl FnOnce(&Control) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let control = session.control().clone();
        let (ready, startup) = std_mpsc::sync_channel(1);
        let task = thread::Builder::new()
            .name("wavegraph-host".into())
            .spawn(move || {
                let runtime = Builder::new_current_thread().enable_all().build()?;
                let result = runtime.block_on(async {
                    attach(session.control())?;
                    if ready.send(Handle::current()).is_err() {
                        return Ok(());
                    }
                    session.run_until(core::future::pending()).await
                });
                // An application's spawn_blocking task may itself be joining
                // this thread. Audio and DSP have already stopped.
                runtime.shutdown_background();
                result
            })?;
        let runtime = match startup.recv() {
            Ok(handle) => handle,
            Err(_) => {
                join(task)?;
                return Err(io::Error::other("host exited during startup"));
            }
        };
        Ok(Self {
            runtime,
            control,
            task: Some(task),
        })
    }

    /// In-process commands and optional RPC for this session.
    #[must_use]
    pub fn control(&self) -> &Control {
        &self.control
    }

    /// Spawn async I/O on the same runtime that services the audio device.
    /// Tasks on this current-thread executor must yield and avoid blocking.
    /// Application-owned blocking tasks can outlive the runtime. Join them
    /// before releasing application resources they use.
    #[must_use]
    pub fn runtime(&self) -> &Handle {
        &self.runtime
    }

    /// Whether the host has exited. Retrieve its result with [`Self::shutdown`].
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.task
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }

    /// Stop playback and join the runtime and DSP workers.
    /// Application tasks submitted with `spawn_blocking` may finish later.
    ///
    /// # Errors
    /// Reports any terminal playback or worker error. A call from the host's
    /// own runtime thread requests shutdown and returns WouldBlock.
    pub fn shutdown(mut self) -> io::Result<()> {
        self.close()
    }

    /// Request shutdown and wait up to `timeout` for DSP and runtime work to
    /// finish. Then join the host OS thread, including its thread-local destructors.
    /// Returns `Ok(false)` if the runtime is still working at the deadline.
    /// The request remains active. A zero duration polls once.
    ///
    /// # Errors
    /// Reports terminal playback or worker errors. Calling from the host's own
    /// runtime thread requests shutdown and returns WouldBlock.
    pub fn shutdown_timeout(&mut self, timeout: Duration) -> io::Result<bool> {
        self.control.request_shutdown();
        let Some(task) = self.task.as_ref() else {
            return Ok(true);
        };
        if task.thread().id() == thread::current().id() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let start = Instant::now();
        while !task.is_finished() {
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Ok(false);
            }
            thread::sleep(remaining.min(Duration::from_millis(1)));
        }
        self.close()?;
        Ok(true)
    }

    fn close(&mut self) -> io::Result<()> {
        self.control.request_shutdown();
        if let Some(task) = self.task.take() {
            if task.thread().id() == thread::current().id() {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "cannot join the host from its own thread",
                ));
            }
            join(task)?;
        }
        Ok(())
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn join(thread: thread::JoinHandle<io::Result<()>>) -> io::Result<()> {
    thread
        .join()
        .map_err(|_| io::Error::other("WaveGraph worker panicked"))?
}

async fn output(
    mode: OutputMode,
    blocks: &mut mpsc::Receiver<Rendered>,
    publisher: &mut Publisher,
) -> io::Result<()> {
    if mode == OutputMode::Headless {
        let period = Duration::from_secs(FRAMES as u64).div_f64(f64::from(engine::RATE));
        let mut clock = core::pin::pin!(time::sleep_until(time::Instant::now()));
        while let Some(block) = blocks.recv().await {
            clock.as_mut().await;
            publisher.submit(&block);
            let next = next_headless_block(clock.deadline(), time::Instant::now(), period);
            clock.as_mut().reset(next);
        }
        return Ok(());
    }
    #[cfg(any(
        target_os = "macos",
        all(target_os = "linux", target_pointer_width = "64"),
        windows
    ))]
    return crate::audio::play(
        engine::RATE.try_into().expect("nonzero sample rate"),
        blocks,
        publisher,
    )
    .await;
    #[cfg(not(any(
        target_os = "macos",
        all(target_os = "linux", target_pointer_width = "64"),
        windows
    )))]
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "device playback requires macOS, 64-bit Linux or Windows; use --headless on this host",
    ))
}

fn next_headless_block(due: time::Instant, now: time::Instant, period: Duration) -> time::Instant {
    // A Windows timer wake can span several 128-frame blocks. Each submitted
    // block advances the sequencer, so keep their deadlines on the sample clock.
    // After a stall longer than 100 ms, resume from now to bound catch-up work.
    let anchor = if now.duration_since(due) > Duration::from_millis(100) {
        now
    } else {
        due
    };
    anchor
        .checked_add(period)
        .expect("one audio block fits in the monotonic clock range")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "node acid tb303 ch=1\noutput left acid.out\noutput right acid.out";

    #[test]
    fn headless_clock_preserves_elapsed_blocks_and_restarts_after_a_stall() {
        let period = Duration::from_millis(3);
        let start = time::Instant::now();
        let at_ms = |ms| {
            start
                .checked_add(Duration::from_millis(ms))
                .expect("test time")
        };
        let wake = at_ms(16);
        let mut due = at_ms(3);
        for _ in 0..5 {
            assert!(due <= wake);
            due = next_headless_block(due, wake, period);
        }
        assert_eq!(due, at_ms(18));

        assert_eq!(
            next_headless_block(due, at_ms(60_000), period),
            at_ms(60_003)
        );
    }

    #[tokio::test]
    async fn editor_observes_303_controls_when_their_block_is_submitted() -> io::Result<()> {
        use wavegraph_303::Parameter;
        use wavegraph_core::parameter::ManualPolicy;

        let (mut session, editor) =
            Session::with_editor(crate::compile(crate::RACK_3389)?, 122, OutputMode::Headless)?;
        session.start_render_ahead();
        let acid = editor.control().graph().node("acid").expect("acid node");
        let initial = editor.bass_performance("acid").expect("bound program");
        let harmony = editor.bass_performance("harmony").expect("second 303");
        assert_eq!(initial.base().cutoff_hz, 315.);
        assert_eq!(harmony.base().cutoff_hz, 707.);
        assert_eq!(editor.bass_performance("desk"), None);

        // Use the ordinary controller ingress, independently of the editor.
        session.control().send(MidiCommand::ControlChange {
            channel: acid.midi_channel.expect("assigned channel"),
            controller: 74,
            value: 127,
        })?;
        let mut changed = initial;
        assert!(
            changed
                .manual(Parameter::Cutoff, 127, ManualPolicy::TakeOver)
                .is_some()
        );
        for _ in 0..8 {
            let block = session.blocks.recv().await.expect("running DSP");
            assert_eq!(editor.bass_performance("acid"), Some(initial));
            let submitted = block.playback.bass_performance(acid.id);
            session.publisher.submit(&block);
            if submitted == Some(changed) {
                assert_eq!(editor.bass_performance("acid"), submitted);
                assert_eq!(editor.bass_performance("harmony"), Some(harmony));
                assert_eq!(editor.option("acid", "cutoff"), Some("315"));
                return Ok(());
            }
        }
        Err(io::Error::other("controller edit did not reach the output"))
    }

    #[cfg(all(unix, feature = "wav"))]
    #[tokio::test]
    async fn remote_catalog_returns_metadata_and_plays_on_the_dsp() -> io::Result<()> {
        use std::{os::unix::net::UnixStream, path::Path};
        use wavegraph_remote::{Client, UnixTransport, media::TrackId};
        let mut session = Session::new(
            crate::compile(crate::MEDIA_PLAYER)?,
            122,
            OutputMode::Headless,
        )?;
        session.start_render_ahead();
        let first = session.blocks.recv().await.expect("running DSP");
        assert_eq!(first.samples, [[0; 2]; FRAMES]);
        session.publisher.submit(&first);
        // Recycle the telemetry frame before receiving another block.
        drop(first);
        let library = wavegraph_media::SongLibrary::open(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
        )?;
        let rpc = session.control().rpc()?.with_media_library(library.into());
        let (peer, server) = UnixStream::pair()?;
        let serve = tokio::spawn(async move { rpc.serve_unix_fd(server.into()).await });
        let mut client = tokio::task::spawn_blocking(move || -> io::Result<_> {
            let mut client = Client::new(UnixTransport::from(peer));
            let timeout = Duration::from_secs(5);
            let node = client.graph(timeout)?.node("song").expect("media node").id;
            // The packaged fixture carries 64 stereo frames of opposite polarity and
            // a one-pixel GIF front cover in an ID3v2.3 tag after the PCM.
            let (id, name) = client.library_entry(TrackId::FIRST, timeout)?.expect("WAV entry");
            assert_eq!(name, "catalog.wav");
            let cursor = id.next().expect("fixture index fits");
            assert!(client.library_entry(cursor, timeout)?.is_none());
            let tags = client.track_metadata(id, false, timeout)?;
            assert!(tags.cover_art.is_none());
            assert_eq!(
                (&*tags.track.title, &*tags.track.artist, &*tags.track.album),
                ("Test Tone", "WaveGraph", "Codec Tests")
            );
            assert!(!tags.title_from_filename);
            assert_eq!(tags.track.path, Path::new("catalog.wav"));
            let image = client.track_metadata(id, true, timeout)?.cover_art.expect("WAV cover");
            assert_eq!(image.media_type, "image/gif");
            assert_eq!(image.data, b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;");
            let stale = TrackId {
                catalog: (id.catalog ^ 1).max(1),
                ..id
            };
            if stale != id {
                assert!(client.play_media(stale, node, timeout).is_err());
            }
            assert!(client.play_media(cursor, node, timeout).is_err());
            assert!(client.play_media(id, u8::MAX, timeout).is_err());
            client.play_media(id, node, timeout)?;
            Ok(client)
        })
        .await??;
        let mut heard = false;
        for _ in 0..16 {
            let block = session.blocks.recv().await.expect("running DSP");
            heard = block.samples.iter().any(|&[l, r]| l > 0 && r < 0);
            if heard {
                break;
            }
        }
        assert!(heard, "selected WAV reached the two native output buses");
        tokio::task::spawn_blocking(move || client.send(MidiCommand::Stop)).await??;
        serve.await??;
        Ok(())
    }

    #[tokio::test]
    async fn editor_submits_silence_until_play_and_reports_the_first_downbeat() -> io::Result<()> {
        let patch = crate::compile(crate::RACK_3389)?;
        let (mut session, editor) = Session::with_editor(patch, 122, OutputMode::Headless)?;
        session.start_render_ahead();
        let mut updates = editor.subscribe_playback();
        for _ in 0..64 {
            let block = session.blocks.recv().await.expect("DSP running");
            assert_eq!(block.samples, [[0; 2]; FRAMES]);
            assert_eq!(block.playback.step, None);
            assert_eq!(block.playback.peaks, [0.; 2]);
            assert!(
                block
                    .playback
                    .measurements
                    .peaks()
                    .all(|(_, p)| p.maximum() == 0.)
            );
            session.publisher.submit(&block);
        }
        // The first submission makes the previously absent components available.
        let idle = updates.current();
        assert!(
            time::timeout(Duration::from_millis(5), updates.changed())
                .await
                .is_err()
        );

        editor.toggle_transport()?;
        // A few previously rendered blocks can be ahead of the command.
        for _ in 0..8 {
            let block = session.blocks.recv().await.expect("DSP running");
            if block.playback.step.is_none() {
                assert_eq!(block.samples, [[0; 2]; FRAMES]);
                session.publisher.submit(&block);
                continue;
            }
            assert_eq!(block.playback.step, Some(0));
            assert!(block.samples.iter().any(|frame| *frame != [0; 2]));
            assert_eq!(editor.playback(), idle);
            session.publisher.submit(&block);
            let observed = time::timeout(Duration::from_secs(1), updates.changed()).await?;
            assert_eq!(observed, Some(block.playback.clone()));
            drop(session);
            assert!(updates.changed().await.is_none());
            return Ok(());
        }
        Err(io::Error::other("first Play did not reach the output"))
    }

    #[test]
    fn standalone_player_starts_on_its_first_block() -> io::Result<()> {
        let mut session =
            Session::new(crate::compile(crate::RACK_3389)?, 122, OutputMode::Headless)?;
        let (samples, _) = session.render_block()?;
        assert!(samples.iter().any(|frame| *frame != [0; 2]));
        Ok(())
    }

    #[test]
    fn offline_pulls_apply_transport_edits_before_handoff_to_live_output() -> io::Result<()> {
        let (mut session, mut editor) =
            Session::with_editor(crate::compile(PATCH)?, 122, OutputMode::Headless)?;
        assert!(!session.render_block()?.1);

        editor.control().send(MidiCommand::Play)?;
        assert!(session.render_block()?.1);

        editor.control().send(MidiCommand::Stop)?;
        assert!(!session.render_block()?.1);

        editor.control().send(MidiCommand::Play)?;
        let checkpoint = editor.submitted_edits()?;
        let host = Host::from_session(session)?;
        host.runtime()
            .block_on(async { time::timeout(Duration::from_secs(2), checkpoint).await? })?;
        assert!(editor.playback().step.is_some());
        host.shutdown()
    }

    #[test]
    fn muted_master_still_publishes_separate_pre_fader_input_sweeps() -> io::Result<()> {
        let patch = "node drum tr808 steps=36!\n\
            gain silent drum.out 0\nnode desk mixer4 levels=0,0,0,0\n\
            connect silent.out desk.a\nconnect drum.out desk.b\n\
            connect silent.out desk.c\nconnect silent.out desk.d\n\
            output left desk.dry\noutput right desk.dry";
        let (host, editor) = Host::start_with_editor(patch, 122, OutputMode::Headless)?;
        editor.toggle_transport()?;
        let start = Instant::now();
        loop {
            if let Some(master) = editor.waveform()
                && let [Some(a), Some(b), Some(c), Some(d)] =
                    core::array::from_fn(|i| editor.mixer_waveform(i))
                && b.samples.iter().any(|&s| s != 0)
            {
                assert!(
                    [master, a, c, d]
                        .iter()
                        .all(|w| w.samples.iter().all(|&s| s == 0))
                );
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "no submitted sweeps"
            );
            thread::sleep(Duration::from_millis(1));
        }
        assert!(editor.mixer_waveform(4).is_none());
        host.shutdown()
    }

    #[test]
    fn rack_edits_reach_the_named_node_and_the_submitted_stereo_block() -> io::Result<()> {
        use crate::rack::Edit;
        let (mut session, editor) =
            Session::with_editor(crate::compile(crate::RACK_3389)?, 122, OutputMode::Headless)?;
        session.start_render_ahead();
        assert_eq!(
            editor
                .edit_effect("acid", Edit::Output(0))
                .expect_err("wrong kind")
                .kind(),
            io::ErrorKind::InvalidInput
        );
        editor.edit_effect("master", Edit::Output(0))?;
        editor.toggle_transport()?;
        let mut muted = false;
        for _ in 0..16 {
            let block = session.blocks.blocking_recv().expect("running DSP");
            if block.playback.step.is_some()
                && block.playback.mixer_peaks.iter().any(|&p| p > 0.)
                && block.samples.iter().all(|f| *f == [0; 2])
            {
                assert_eq!(block.playback.peaks, [0.; 2]);
                muted = true;
                break;
            }
        }
        assert!(muted, "post-master silence with a live instrument input");
        editor.edit_effect("master", Edit::Output(128))?;
        for _ in 0..16 {
            let block = session.blocks.blocking_recv().expect("running DSP");
            if block.samples.iter().any(|f| *f != [0; 2]) {
                assert!(block.playback.peaks.iter().any(|&p| p > 0.));
                return Ok(());
            }
        }
        Err(io::Error::other("master fader never reopened"))
    }

    #[test]
    fn in_process_session_reports_submitted_audio_and_obeys_live_edits() -> io::Result<()> {
        let (host, mut editor) =
            Host::start_with_editor(crate::RACK_3389, 122, OutputMode::Headless)?;
        assert_eq!(editor.tempo(), 122);
        assert!(editor.set_tempo(301).is_err());
        assert_eq!(editor.tempo(), 122);
        editor.set_tempo(135)?;
        assert_eq!(editor.tempo(), 135);
        let acid = editor.patterns()[0].node;
        assert_eq!(editor.option("acid", "cutoff"), Some("315"));
        editor.set_step(acid, 0, &[])?;
        editor.toggle_transport()?;
        assert!(editor.patterns()[0].steps[0].is_empty());
        assert_eq!(
            editor
                .set_step(acid, usize::MAX, &[])
                .expect_err("unknown step")
                .kind(),
            io::ErrorKind::InvalidInput
        );
        let start = Instant::now();
        while editor.playback().step.is_none()
            || editor.playback().peaks == [0.0; 2]
            || editor
                .waveform()
                .is_none_or(|wave| wave.samples.iter().all(|&s| s == 0))
        {
            assert!(start.elapsed() < Duration::from_secs(5), "no audible block");
            thread::sleep(Duration::from_millis(1));
        }
        editor.control().send(MidiCommand::Stop)?;
        while editor.playback().step.is_some() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "stop was not consumed"
            );
            thread::sleep(Duration::from_millis(1));
        }
        host.shutdown()?;
        assert_eq!(
            editor.set_tempo(100).expect_err("host stopped").kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(editor.tempo(), 135);
        Ok(())
    }

    #[test]
    fn a_blocking_client_can_join_its_host() -> io::Result<()> {
        let host = Host::start(PATCH, 122, OutputMode::Headless)?;
        let (done, result) = std_mpsc::channel();
        let runtime = host.runtime().clone();
        runtime.spawn_blocking(move || done.send(host.shutdown()));
        result
            .recv_timeout(Duration::from_secs(5))
            .map_err(io::Error::other)?
    }

    #[test]
    fn timed_shutdown_keeps_the_worker_for_a_later_join() -> io::Result<()> {
        let mut host = Host::start(PATCH, 122, OutputMode::Headless)?;
        let (entered, started) = std_mpsc::channel();
        let (release, wait) = std_mpsc::channel::<()>();
        host.runtime().spawn(async move {
            // Simulate an output backend that is slow to return to the executor.
            let _ = entered.send(());
            let _ = wait.recv_timeout(Duration::from_secs(5));
        });
        started
            .recv_timeout(Duration::from_secs(5))
            .map_err(io::Error::other)?;
        assert!(!host.shutdown_timeout(Duration::ZERO)?);
        assert!(!host.is_finished());
        drop(release);
        assert!(host.shutdown_timeout(Duration::from_secs(5))?);
        assert!(host.is_finished());
        Ok(())
    }

    #[cfg(all(feature = "ffi", unix))]
    #[test]
    fn embedded_start_requires_a_connected_stream() -> io::Result<()> {
        use std::{fs::File, os::unix::net::UnixDatagram};

        let (datagram, _peer) = UnixDatagram::pair()?;
        for fd in [datagram.into(), File::open("/dev/null")?.into()] {
            let error = Host::start_unix(crate::compile(PATCH)?, 122, OutputMode::Headless, fd)
                .expect_err("descriptor is not a connected stream");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
        Ok(())
    }

    #[cfg(all(feature = "ffi", unix))]
    #[test]
    fn remote_request_terminates_workers_before_the_owner_joins() -> io::Result<()> {
        use std::os::unix::net::UnixStream;
        use wavegraph_remote::{Client, UnixTransport};

        let (server, peer) = UnixStream::pair()?;
        let host = Host::start_unix(
            crate::compile(PATCH)?,
            122,
            OutputMode::Headless,
            server.into(),
        )?;
        Client::new(UnixTransport::from(peer)).request_shutdown()?;
        let start = Instant::now();
        while !host.is_finished() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "remote shutdown did not stop the host"
            );
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            host.control()
                .send(MidiCommand::Play)
                .expect_err("DSP has exited")
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        host.shutdown()
    }

    #[test]
    fn malformed_output_bus_is_rejected_during_binding() -> io::Result<()> {
        let mut patch = crate::compile(PATCH)?;
        patch.outputs[0] = 255;
        assert_eq!(
            crate::check(patch.clone(), 122)
                .expect_err("invalid output")
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            Session::new(patch, 122, OutputMode::Headless)
                .expect_err("invalid output")
                .kind(),
            io::ErrorKind::InvalidData
        );
        Ok(())
    }

    #[test]
    fn failed_bind_returns_the_renderer_error_to_the_owner() {
        let error = Host::start(PATCH, 0, OutputMode::Headless).expect_err("invalid tempo");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("tempo"));
    }

    #[test]
    fn dropping_an_unpolled_session_releases_only_its_worker() -> io::Result<()> {
        let start = || Session::new(crate::compile(PATCH)?, 122, OutputMode::Headless);
        let first = start()?;
        let second = start()?;
        let control = first.control().clone();
        assert_ne!(control.graph().session, second.control().graph().session);
        drop(first);
        assert_eq!(
            control
                .send(MidiCommand::Stop)
                .expect_err("worker exited")
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        second.control().send(MidiCommand::Play)?;
        Ok(())
    }
}
