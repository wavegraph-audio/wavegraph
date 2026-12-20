//! Compose in beats before playback. A note owns both ends of its gate.
//! Each end also retains its place among simultaneous controller changes.
//! Only compilation expands gates into the scheduler's ordered messages.

use crate::{Beat, BeatDuration, Timed};
use alloc::vec::Vec;
use core::fmt;
use wavegraph_core::{
    midi::{MidiMessage, Note},
    parameter::Descriptor,
};

mod automation;
mod compile;
mod groove;
mod transform;
pub use automation::Curve;

/// One action on a single destination. The host binds that destination.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PhraseEvent {
    /// A MIDI note, release, or controller change.
    Midi(MidiMessage),
    /// Connect this note to the previous pitch without a fresh attack.
    /// A host can forward this directly to a slide-aware voice.
    Slide(Note),
    /// A native setting validated against the instrument's descriptor.
    Set {
        /// Stable, instrument-local ID.
        parameter: u16,
        /// Value in the descriptor's native units.
        value: f32,
    },
}

/// A phrase could not be prepared for playback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhraseError {
    /// A rational result cannot be represented.
    Time,
    /// An invalid extent, interval, or subdivision count.
    Range,
    /// A pitch, velocity, or controller is outside the musical MIDI range.
    Midi,
    /// A native value or its automation is invalid for the descriptor.
    Parameter,
    /// Unordered, unmatched, or zero-length source events.
    Clip,
    /// Two gates claim the same pitch at the same time on this destination.
    Overlap,
    /// A composition exceeds available storage.
    Capacity,
}

impl fmt::Display for PhraseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Time => "unrepresentable musical time",
            Self::Range => "invalid phrase extent or subdivision",
            Self::Midi => "invalid musical MIDI data",
            Self::Parameter => "invalid parameter or automation value",
            Self::Clip => "invalid clip ordering or note pairing",
            Self::Overlap => "overlapping notes of the same pitch",
            Self::Capacity => "phrase exceeds available storage",
        })
    }
}

impl core::error::Error for PhraseError {}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Edge {
    at: Beat,
    order: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Gate {
    on: Edge,
    off: Edge,
    note: Note,
    slide: bool,
}

/// An explicitly sized musical phrase for one instrument, including rests.
///
/// Build on a control thread. Builders consume the value so a chain can reuse
/// its storage. Transforms borrow the source and return an independent result.
/// [`compile`](Self::compile) produces a slice suitable for [`crate::Scheduler`].
#[derive(Clone, Debug, PartialEq)]
pub struct Phrase {
    length: BeatDuration,
    gates: Vec<Gate>,
    points: Vec<(Edge, PhraseEvent)>,
    orders: usize,
}

impl Phrase {
    /// A rest of the given length. Zero length is the identity for concatenation.
    #[must_use]
    pub const fn new(length: BeatDuration) -> Self {
        Self {
            length,
            gates: Vec::new(),
            points: Vec::new(),
            orders: 0,
        }
    }

    /// Span in quarter notes, including trailing silence.
    #[must_use]
    pub const fn length(&self) -> BeatDuration {
        self.length
    }

    fn end(&self) -> Beat {
        Beat::from(self.length)
    }

    fn edge(&mut self, at: Beat) -> Result<Edge, PhraseError> {
        if at > self.end() {
            return Err(PhraseError::Range);
        }
        let order = self.orders;
        self.orders = order.checked_add(1).ok_or(PhraseError::Capacity)?;
        Ok(Edge { at, order })
    }

    /// Hold a MIDI note for a positive duration. Velocity controls the accent.
    ///
    /// # Errors
    /// Rejects invalid MIDI, zero duration, and gates outside the phrase.
    pub fn note(self, at: Beat, note: Note, duration: BeatDuration) -> Result<Self, PhraseError> {
        self.gate(at, note, duration, false)
    }

    /// Strike at velocity 127, above the WaveGraph 303's accent threshold.
    ///
    /// # Errors
    /// As for [`note`](Self::note).
    pub fn accent(self, at: Beat, number: u8, duration: BeatDuration) -> Result<Self, PhraseError> {
        self.note(
            at,
            Note {
                number,
                velocity: 127,
            },
            duration,
        )
    }

    /// Slide into this pitch. The articulation travels with the destination note.
    ///
    /// # Errors
    /// As for [`note`](Self::note).
    pub fn slide(self, at: Beat, note: Note, duration: BeatDuration) -> Result<Self, PhraseError> {
        self.gate(at, note, duration, true)
    }

    fn gate(
        mut self,
        at: Beat,
        note: Note,
        duration: BeatDuration,
        slide: bool,
    ) -> Result<Self, PhraseError> {
        if MidiMessage::On(note).encode(0).is_none() {
            return Err(PhraseError::Midi);
        }
        if duration == BeatDuration::ZERO {
            return Err(PhraseError::Range);
        }
        let on = self.edge(at)?;
        let off = self.edge(at.checked_add(duration).ok_or(PhraseError::Time)?)?;
        self.gates.push(Gate {
            on,
            off,
            note,
            slide,
        });
        Ok(self)
    }

    /// Insert a MIDI CC. Channel mode commands belong to the transport.
    ///
    /// # Errors
    /// Rejects controllers above 119, values above 127, and positions past the end.
    pub fn control(mut self, at: Beat, cc: u8, value: u8) -> Result<Self, PhraseError> {
        if cc >= 120 || value > 127 {
            return Err(PhraseError::Midi);
        }
        let edge = self.edge(at)?;
        self.points
            .push((edge, PhraseEvent::Midi(MidiMessage::Control(cc, value))));
        Ok(self)
    }

    /// Set a native parameter, for example a cutoff frequency in Hz.
    ///
    /// # Errors
    /// Rejects read-only parameters, invalid values, and positions past the end.
    pub fn set(
        mut self,
        at: Beat,
        parameter: &Descriptor,
        value: f32,
    ) -> Result<Self, PhraseError> {
        if !parameter.writable || !parameter.accepts(value) {
            return Err(PhraseError::Parameter);
        }
        let edge = self.edge(at)?;
        self.points.push((
            edge,
            PhraseEvent::Set {
                parameter: parameter.id,
                value,
            },
        ));
        Ok(self)
    }
}
