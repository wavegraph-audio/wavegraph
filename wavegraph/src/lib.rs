//! Run WaveGraph text patches in a desktop application or with the `wavegraph` player.
//!
//! A `.wg` patch names its instruments and effects, connects their signal ports and
//! selects two output buses. The bundled [`RACK_3389`] connects two bass lines and
//! two drum machines to a stereo mixer with reverb and delay.
//!
//! # Embed the host
//!
//! Use `wavegraph = { version = "0.3.0-pre", default-features = false }` for a library
//! dependency. Enable `phrases` to launch live loops through `Control` on the
//! same clock as the rack. The default build includes this feature.
#![cfg_attr(
    any(unix, windows),
    doc = "Start a [`Host`] from a synchronous application or run a [`Session`] on your own Tokio runtime.",
    doc = "Send MIDI through [`Control`] or serve a control connection with [`Rpc`]."
)]
//!
//! To inspect a patch offline, [`compile`] its routing into bytecode and [`check`]
//! that its native processors bind. The resulting [`Graph`] exposes their MIDI
//! channels and signal connections.
//!
//! ```
//! use wavegraph::{RACK_3389, check, compile};
//!
//! let graph = check(compile(RACK_3389)?, 122)?;
//! let bass = graph.node("acid").expect("3389 has a bass line named acid");
//! assert_eq!(bass.kind, "tb303");
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! # Play a patch
//!
//! The default `cli` feature builds the `wavegraph` player. Run it with a filename
//! or omit the filename to hear 3389. The [player guide](guide::player) covers
//! playback, audio outputs and controlling the rack from `wr` on Unix.
//!
//! # Write a patch
//!
//! Start with the [four-step bass line](guide::patches) for `.wg` syntax,
//! instrument options and note maps. The [effects reference](guide::effects)
//! lists signal ports, mixer and insert settings, and MIDI CCs.
//!
//! # Start and stop the host from C
//!
//! On Unix, enable the `ffi` feature and pass one end of a socketpair to the
//! host. The [C API guide](guide::c_api) covers building the shared library,
//! descriptor and patch ownership, and shutdown.
#![cfg_attr(not(feature = "ffi"), forbid(unsafe_code))]
#![deny(unsafe_code)]

extern crate alloc;

#[cfg(any(
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64"),
    windows
))]
mod audio;
mod bindings;
pub mod catalog;
#[cfg(any(unix, windows))]
mod editor;
mod effects;
mod engine;
#[cfg(all(unix, feature = "ffi"))]
#[allow(unsafe_code)]
mod ffi;
#[cfg(doc)]
pub mod guide;
#[cfg(any(unix, windows))]
mod host;
#[cfg(feature = "phrases")]
pub mod live;
#[cfg(feature = "media-player")]
mod media_player;
mod nodes;
pub mod rack;
#[cfg(any(unix, windows))]
mod rpc;
#[cfg(any(unix, windows))]
mod scope;
mod sequencer;
pub mod telemetry;
mod voices;

#[cfg(any(
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64"),
    windows
))]
pub use audio::SystemOutput;
pub use bindings::TrackBinding;
pub use catalog::{BUILTINS, InstrumentCatalog, SavedInstrument};
#[cfg(any(unix, windows))]
pub use editor::{
    BankEdit, BankStep, Editor, Playback, PlaybackUpdates, SceneLane, SlotPlayback, TrackSceneLane,
};
pub use engine::RATE as SAMPLE_RATE;
#[cfg(any(unix, windows))]
pub use host::{Control, Host, OutputMode, Session};
#[cfg(any(unix, windows))]
pub use rpc::Rpc;
#[cfg(unix)]
pub use rpc::UnixServer;
#[cfg(all(unix, feature = "hardware"))]
pub use rpc::midi_outputs;
#[cfg(any(unix, windows))]
pub use scope::Waveform;
#[cfg(feature = "phrases")]
pub use sequencer::compile_phrase;
pub use sequencer::performance_events::{BAR_TICKS, BarLaunch, BassMotion, BassPoint, TakeEvents};
pub use sequencer::song::{Arrangement, ArrangementPlayback, Scene};
pub use sequencer::{ClipEvent, Pattern, PatternBank, PatternClip, SlotSnapshot, Step, TrackBank};
use std::io;
pub use wavegraph_compiler::CompiledPatch;
pub use wavegraph_core::midi::{MidiMessage, Note};
#[cfg(feature = "media-player")]
pub use wavegraph_media as media;
pub use wavegraph_remote::{Channel, Graph, MidiCommand};
pub use wavegraph_sequencer::song::LoopBars;
pub use wavegraph_sequencer::track::{InstrumentId, TrackId};
#[cfg(feature = "phrases")]
pub use wavegraph_sequencer::{
    Beat, BeatDuration, Clock, Curve, Phrase, PhraseError, PhraseEvent, ScheduleError, Scheduler,
    Shuffle, Timed,
};

#[cfg(feature = "media-player")]
const _: () = assert!(SAMPLE_RATE == media::SAMPLE_RATE);

/// A single remotely selectable media node routed to the stereo output.
#[cfg(feature = "media-player")]
pub const MEDIA_PLAYER: &str = "node song media\noutput left song.left\noutput right song.right";

/// Factory rack with two bass lines, an 808, a 909 and their effects.
///
/// MIDI channels 1–4 address the instruments, 5–8 the channel strips, 9 the
/// mixer, 10 the reverb, 11 the delay and 12 the stereo master. The 909 kick
/// feeds the strips' sidechain inputs.
#[doc = concat!("See the [patch source](https://docs.rs/crate/wavegraph/", env!("CARGO_PKG_VERSION"), "/source/patches/3389.wg).")]
pub const RACK_3389: &str = include_str!("../patches/3389.wg");

/// Compile source against the desktop host's native node catalog.
///
/// Resolves node kinds, signal ports and routing. The [`CompiledPatch`] retains
/// the node options for binding. Call [`check`] to validate their values before
/// playback. See the [patch guide](crate::guide::patches) for a working `.wg` file.
///
/// # Errors
/// Returns [`InvalidData`](io::ErrorKind::InvalidData) for invalid syntax or routing,
/// including unknown node kinds, missing connections and cycles.
pub fn compile(source: &str) -> io::Result<CompiledPatch> {
    engine::compile(source)
}

/// Bind a compiled patch and inspect its graph without opening an audio device.
///
/// The returned [`Graph`] describes the native nodes, their MIDI channel bindings,
/// the signal program and its stereo outputs. Use [`Graph::node`] to look up an
/// alias and [`Graph::connections`] to trace its wiring.
///
/// # Errors
/// Returns [`InvalidData`](io::ErrorKind::InvalidData) for invalid native node
/// options, an unusable program or a tempo outside 30–300 BPM.
pub fn check(patch: CompiledPatch, bpm: u16) -> io::Result<Graph> {
    engine::with_renderer(patch, bpm, |_, graph| Ok(graph))
}
