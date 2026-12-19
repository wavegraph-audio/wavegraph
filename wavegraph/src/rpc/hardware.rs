//! One named MIDI destination and an optional graph master recorder.
//! The local host owns the devices and directory handles. A remote request
//! only names an instrument node and a generation-qualified catalog entry.

use super::{Rpc, media::Export};
use crate::Session;
use alloc::sync::Arc;
use core::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use std::{
    io,
    sync::Mutex,
    thread::{self, JoinHandle},
    time::Instant,
};
use wavegraph_audio::FRAMES;
use wavegraph_media::{
    Exports, SongLibrary,
    midi::Performance,
    record::{Recorder, Take},
};
use wavegraph_remote::media::{self, Action, Failure, Record};

#[cfg(test)]
mod tests;

type SendMidi = Box<dyn FnMut(&[u8]) -> io::Result<()> + Send>;
type Output = Arc<Mutex<SendMidi>>;

/// List host MIDI output names. A label must match one port exactly.
/// # Errors
/// Reports MIDI initialization and discovery failures, or
/// [`io::ErrorKind::Unsupported`] on targets without a native MIDI driver.
pub fn midi_outputs() -> io::Result<Vec<String>> {
    native::outputs()
}

#[cfg(any(
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
))]
mod native {
    use super::{SendMidi, io};

    pub(super) fn outputs() -> io::Result<Vec<String>> {
        let client = midir::MidiOutput::new("WaveGraph").map_err(io::Error::other)?;
        client
            .ports()
            .iter()
            .map(|p| client.port_name(p).map_err(io::Error::other))
            .collect()
    }

    pub(super) fn connect(name: &str) -> io::Result<SendMidi> {
        let client = midir::MidiOutput::new("WaveGraph").map_err(io::Error::other)?;
        let matches: Vec<_> = client
            .ports()
            .into_iter()
            .filter(|p| client.port_name(p).is_ok_and(|label| label == name))
            .collect();
        let [port] = matches.as_slice() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "select exactly one named MIDI output",
            ));
        };
        let mut connection = client
            .connect(port, "WaveGraph external")
            .map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Box::new(move |message| {
            connection.send(message).map_err(io::Error::other)
        }))
    }
}

#[cfg(not(any(
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
)))]
mod native {
    use super::{SendMidi, io};

    pub(super) fn outputs() -> io::Result<Vec<String>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(super) fn connect(_: &str) -> io::Result<SendMidi> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl Session {
    /// Export read-only catalogs, an optional create-only WAV directory and
    /// an optional MIDI output. Call once before starting the session.
    /// # Errors
    /// Reports unavailable directories, invalid routes and device errors.
    pub fn export_media(&mut self, roots: Exports, port: Option<&str>) -> io::Result<Rpc> {
        self.export_with(roots, port.map(native::connect).transpose()?)
    }

    fn export_with(&mut self, roots: Exports, send: Option<SendMidi>) -> io::Result<Rpc> {
        let mut rpc = self.control().rpc()?;
        let node = self
            .control()
            .graph()
            .nodes
            .iter()
            .find(|n| n.kind == "external")
            .and_then(|n| n.midi_channel.map(|ch| (n.id, ch.number())));
        if send.is_some() && node.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MIDI output requires an external node",
            ));
        }
        let library = scan(&roots)?;
        let recorder = roots.recordings().map(|dir| {
            let (recorder, tap) = Recorder::new(dir, crate::SAMPLE_RATE);
            self.set_recording_tap(tap);
            recorder
        });
        let mut export = Export::new(Arc::new(library));
        export.hardware = Some(Hardware {
            roots,
            epoch: Arc::default(),
            state: Mutex::new(State {
                destination: node
                    .zip(send)
                    .map(|((id, channel), send)| (id, channel, Arc::new(Mutex::new(send)))),
                recorder,
                manual: None,
                player: None,
                last: "idle".into(),
            }),
        });
        rpc.media = Some(Arc::new(export));
        Ok(rpc)
    }
}

fn scan(roots: &Exports) -> io::Result<SongLibrary> {
    #[cfg(feature = "onelibrary")]
    let key = std::env::var("WAVEGRAPH_ONELIBRARY_KEY").ok();
    #[cfg(not(feature = "onelibrary"))]
    let key: Option<String> = None;
    let library = roots.scan(key.as_deref())?;
    if let Some(notice) = library.notice() {
        tracing::warn!("{notice}");
    }
    Ok(library)
}

pub(super) struct Hardware {
    roots: Exports,
    epoch: Arc<AtomicUsize>,
    state: Mutex<State>,
}

impl core::fmt::Debug for Hardware {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Hardware").finish_non_exhaustive()
    }
}

struct State {
    destination: Option<(u8, u8, Output)>,
    recorder: Option<Recorder<FRAMES>>,
    manual: Option<Take>,
    player: Option<JoinHandle<io::Result<String>>>,
    last: String,
}

impl State {
    fn reap(&mut self, stop_playback: bool) {
        if self
            .player
            .as_ref()
            .is_some_and(|h| stop_playback || h.is_finished())
            && let Some(job) = self.player.take()
        {
            self.last = job
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("player panicked")))
                .unwrap_or_else(|e| {
                    tracing::error!(%e, "external performance failed");
                    "failed: check host log".into()
                });
        }
        // Stopping a deck or the transport must not cut off a manual mix recording.
        if self.manual.as_ref().is_some_and(Take::ended) {
            self.last = self
                .finish()
                .unwrap_or_else(|_| "recording failed: check host log".into());
        }
    }

    fn finish(&mut self) -> Result<String, Failure> {
        let take = self.manual.take().ok_or(Failure::Invalid)?;
        let result = take.finish().map_err(|e| {
            self.last = "recording failed: check host log".into();
            unavailable(e)
        })?;
        let saved = format!("saved recorded/{result}");
        self.last = if self.player.is_some() {
            "playing".into()
        } else {
            saved.clone()
        };
        Ok(saved)
    }

    fn arm(&mut self) -> Result<Take, Failure> {
        if self.manual.is_some() || self.player.is_some() {
            return Err(Failure::Busy);
        }
        self.recorder
            .as_mut()
            .ok_or(Failure::Disabled)?
            .start()
            .map_err(unavailable)
    }
}

fn unavailable(e: io::Error) -> Failure {
    tracing::error!(%e, "media operation failed");
    Failure::Unavailable
}

impl Drop for Hardware {
    fn drop(&mut self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.state
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .reap(true);
    }
}

impl Export {
    // Stop invalidates pending file opens before waiting for the control lock.
    // Audio submission, disk writes and timed MIDI never contend for this lock.
    pub(super) async fn stop(self: &Arc<Self>) {
        let Some(hw) = &self.hardware else { return };
        hw.epoch.fetch_add(1, Ordering::AcqRel);
        let export = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(hw) = &export.hardware
                && let Ok(mut state) = hw.state.lock()
            {
                // Also cancel a job admitted between the signal and this lock.
                hw.epoch.fetch_add(1, Ordering::AcqRel);
                state.reap(true);
            }
        })
        .await;
    }

    pub(super) async fn action(
        self: &Arc<Self>,
        action: Action,
        automatic: bool,
    ) -> Result<String, Failure> {
        let _permit = self.workers.try_acquire().map_err(|_| Failure::Busy)?;
        let epoch = self
            .hardware
            .as_ref()
            .ok_or(Failure::Disabled)?
            .epoch
            .load(Ordering::Acquire);
        let export = self.clone();
        tokio::task::spawn_blocking(move || {
            let hw = export.hardware.as_ref().ok_or(Failure::Disabled)?;
            let mut state = hw.state.try_lock().map_err(|_| Failure::Busy)?;
            state.reap(false);
            if hw.epoch.load(Ordering::Acquire) != epoch {
                return Err(Failure::Busy);
            }
            match action {
                Action::Status => match (&state.manual, &state.player) {
                    (Some(t), None) => Ok(format!("recording recorded/{}", t.name())),
                    _ => Ok(state.last.clone()),
                },
                Action::Rescan => {
                    if state.player.is_some() || state.manual.is_some() {
                        return Err(Failure::Busy);
                    }
                    let fresh = scan(&hw.roots).map_err(unavailable)?;
                    let n = fresh.entries().len();
                    *export.library.write().map_err(|_| Failure::Unavailable)? = Arc::new(fresh);
                    Ok(format!("{n} entries. Run library for new IDs."))
                }
                Action::Record => {
                    let recording = state.arm()?;
                    state.last = format!("recording recorded/{}", recording.name());
                    state.manual = Some(recording);
                    Ok(state.last.clone())
                }
                Action::Finish => state.finish(),
                Action::Take { track, node } => {
                    if state.player.is_some() {
                        return Err(Failure::Busy);
                    }
                    let (id, channel, output) =
                        state.destination.clone().ok_or(Failure::Disabled)?;
                    if id != node {
                        return Err(Failure::WrongNode);
                    }
                    let library = export.snapshot()?;
                    let media::Selection::Play { source, .. } =
                        media::resolve(&library, Record::Play { track, node })?
                    else {
                        return Err(Failure::Invalid);
                    };
                    if !wavegraph_media::midi::supports_path(source.name()) {
                        return Err(Failure::WrongNode);
                    }
                    let performance = Performance::open(&source, channel).map_err(unavailable)?;
                    if hw.epoch.load(Ordering::Acquire) != epoch {
                        return Err(Failure::Busy);
                    }
                    let recording = if automatic { Some(state.arm()?) } else { None };
                    let status = match recording.as_ref().or(state.manual.as_ref()) {
                        Some(t) => format!("playing + recording recorded/{}", t.name()),
                        None => "playing".into(),
                    };
                    let generation = hw.epoch.clone();
                    state.player = Some(
                        thread::Builder::new()
                            .name("wavegraph-midi".into())
                            .spawn(move || {
                                let cancelled = || generation.load(Ordering::Acquire) != epoch;
                                let mut output = output
                                    .lock()
                                    .map_err(|_| io::Error::other("MIDI output unavailable"))?;
                                perform(&performance, output.as_mut(), recording, cancelled)
                            })
                            .map_err(unavailable)?,
                    );
                    state.last = status.clone();
                    Ok(status)
                }
                _ => Err(Failure::Invalid),
            }
        })
        .await
        .map_err(|_| Failure::Unavailable)?
    }
}

// Check Stop even inside long rests. Send late notes in original order.
// Absolute deadlines prevent one slow send from shifting all later notes.
fn wait_until(deadline: Instant, cancel: &impl Fn() -> bool) -> bool {
    while !cancel() {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return true;
        };
        thread::sleep(left.min(Duration::from_millis(2)));
    }
    false
}

fn perform(
    performance: &Performance,
    send: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    take: Option<Take>,
    stopped: impl Fn() -> bool,
) -> io::Result<String> {
    let cancel = || stopped() || take.as_ref().is_some_and(Take::ended);
    if let Some(t) = &take {
        let armed = Instant::now();
        while !t.ready() && !cancel() {
            if armed.elapsed() > Duration::from_secs(2) {
                return Err(io::Error::other("no input blocks"));
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
    // Let the interface settle before the first note. The physical round trip
    // is unknown, so preserve the lead-in and a half-second release tail.
    let lead = if take.is_some() {
        Duration::from_millis(100)
    } else {
        Duration::ZERO
    };
    let deadline = |base: Instant, offset| {
        base.checked_add(offset)
            .ok_or_else(|| io::Error::other("MIDI deadline out of range"))
    };
    let start = deadline(Instant::now(), lead)?;
    let mut held = [0_u32; 128];
    let mut sustain = false;
    let mut channel = 0;
    let result = (|| {
        for event in &performance.events {
            if !wait_until(deadline(start, event.at)?, &cancel) {
                return Ok(());
            }
            let [status, key, value] = event.bytes;
            channel = status & 15;
            let count = &mut held[usize::from(key)];
            // Count each Note On even if the send fails partway through.
            if status & 0xf0 == 0x90 {
                *count = count.saturating_add(1);
            }
            send(&event.bytes)?;
            match status & 0xf0 {
                0x80 => *count = count.saturating_sub(1),
                0xb0 if key == 64 => sustain = value >= 64,
                _ => {}
            }
        }
        wait_until(deadline(start, performance.duration)?, &cancel);
        Ok::<_, io::Error>(())
    })();

    // A chord, slide or sustain pedal may still be down on Stop or EOF.
    // Attempt every release even after one failed send. Leave other channels alone.
    let mut done = result;
    if sustain {
        done = done.and(send(&[0xb0 | channel, 64, 0]));
    }
    for (key, count) in (0_u8..128).zip(held) {
        for _ in 0..count {
            done = done.and(send(&[0x80 | channel, key, 0]));
        }
    }
    done?;
    if take.is_some() {
        wait_until(
            deadline(Instant::now(), Duration::from_millis(500))?,
            &cancel,
        );
    }
    if let Some(t) = take {
        Ok(format!("saved recorded/{}", t.finish()?))
    } else {
        Ok("idle".into())
    }
}
