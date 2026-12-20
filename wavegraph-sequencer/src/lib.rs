#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

#[cfg(feature = "alloc")]
extern crate alloc;

mod beat;
pub mod clip;
mod clock;
pub mod drum;
#[cfg(feature = "alloc")]
mod phrase;
mod schedule;
mod shuffle;
pub mod song;
pub mod track;
mod transport;

pub use beat::{Beat, BeatDuration};
pub use clock::Clock;
#[cfg(feature = "alloc")]
pub use phrase::{Curve, Phrase, PhraseError, PhraseEvent};
pub use schedule::{ScheduleError, Scheduler, Timed};
pub use shuffle::Shuffle;
pub use transport::Transport;

/// Sequencer ticks per quarter note.
pub const TICKS_PER_BEAT: u16 = 32;
/// Sequencer ticks per sixteenth-note step.
pub const TICKS_PER_STEP: u16 = 8;
/// Sequencer ticks per four-beat bar.
pub const TICKS_PER_BAR: u16 = 128;
