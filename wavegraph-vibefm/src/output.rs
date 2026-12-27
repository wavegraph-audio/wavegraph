//! The VIBE's single pitch/gate pair and MIDI channel 1 mirror one melodic line.

use wavegraph_core::{
    component::ComponentStore,
    midi::{MidiMessage, Note},
};
use wavegraph_sequencer::track::{NoteRoute, TrackId};

/// The route follows a melodic strip. Polyphonic patches send the current
/// root so MIDI and the single pitch/gate pair agree even during a chord.
pub(crate) const BASS_TRACKS: [TrackId; 4] = [
    TrackId::new(1).expect("first track"),
    TrackId::new(2).expect("second track"),
    TrackId::new(3).expect("third track"),
    TrackId::new(4).expect("fourth track"),
];
pub(crate) const DISCONNECTED: NoteRoute<u8> = NoteRoute::new(0);

/// A transition that the voice has already resolved from live and clip notes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NoteChange {
    Play { note: Note, slide: bool },
    Release,
}

pub(crate) trait Port {
    /// False when the SDK cannot queue the message for this block.
    fn midi(&mut self, frame: usize, bytes: [u8; 3]) -> bool;
    fn pitch(&mut self, volts: f32);
    fn gate(&mut self, high: bool);
}

pub(crate) struct Output<P> {
    pub(crate) route: NoteRoute<u8>,
    pub(crate) port: P,
    note: Option<Note>,
    recover_midi: bool,
    cv_pitch: Option<u8>,
    gate_high: bool,
    gate_break: bool,
}

impl<P: Port> Output<P> {
    pub(crate) fn new(port: P) -> Self {
        Self {
            route: DISCONNECTED,
            port,
            note: None,
            recover_midi: false,
            cv_pitch: None,
            gate_high: false,
            gate_break: false,
        }
    }

    pub(crate) fn send(&mut self, track: TrackId, frame: usize, change: NoteChange) {
        if self.route.get(track).is_none() {
            return;
        }
        let old = self.note;
        let (next, slide) = match change {
            NoteChange::Play { note, slide } => (Some(note), slide),
            NoteChange::Release => (None, false),
        };
        self.note = next;
        self.gate_break |= !slide || self.cv_note().is_none();
        // MIDI-to-CV converters recognize legato by overlapping notes. At
        // the same frame, strike the new pitch before releasing the old one.
        // A tied repeat already owns the external gate.
        if slide && let (Some(old), Some(next)) = (old, next) {
            if old.number != next.number {
                self.midi(frame, MidiMessage::On(next));
                self.midi(frame, MidiMessage::Off(old.number));
            }
            return;
        }
        if let Some(old) = old {
            self.midi(frame, MidiMessage::Off(old.number));
        }
        if let Some(next) = next {
            self.midi(frame, MidiMessage::On(next));
        }
    }

    fn midi(&mut self, frame: usize, message: MidiMessage) {
        if !self.recover_midi {
            let bytes = message
                .encode(self.route.destination)
                .expect("validated rack MIDI");
            self.recover_midi = !self.port.midi(frame, bytes);
        }
    }

    fn cv_note(&self) -> Option<u8> {
        self.note
            .map(|n| n.number)
            .filter(|n| (36..=96).contains(n))
    }

    pub(crate) fn release(&mut self) {
        if let Some(track) = self.route.source() {
            self.send(track, 0, NoteChange::Release);
        }
    }

    pub(crate) fn disconnect(&mut self) {
        self.release();
        self.route = DISCONNECTED;
    }

    /// Reinitialization may interrupt a held note. Carry a failed MIDI
    /// release into the next audio callback, after the host drains its queue.
    pub(crate) fn reset(&mut self) {
        self.disconnect();
        self.gate_high = false;
        self.gate_break = false;
        self.cv_pitch = None;
        self.port.gate(false);
        self.port.pitch(0.0);
    }

    pub(crate) fn finish_block(&mut self, last_frame: usize) {
        // A failed send can strand either pitch in a slide. Silence our
        // dedicated channel and restore its current note once space returns.
        if self.recover_midi {
            self.recover_midi = false;
            self.midi(last_frame, MidiMessage::Control(123, 0));
            if let Some(note) = self.note {
                self.midi(last_frame, MidiMessage::On(note));
            }
        }
        // The rear jacks expose levels at block boundaries. Leave one
        // boundary low for a retrigger. A slide changes only the pitch,
        // and a release holds the last voltage with the gate low.
        let pitch = self.cv_note();
        if let Some(n) = pitch
            && self.cv_pitch != pitch
        {
            self.port.pitch((f32::from(n) - 36.0) / 12.0);
            self.cv_pitch = pitch;
        }
        let high = pitch.is_some() && !(self.gate_high && self.gate_break);
        if high != self.gate_high {
            self.port.gate(high);
            self.gate_high = high;
        }
        self.gate_break = false;
    }
}

#[cfg(test)]
impl Port for () {
    fn midi(&mut self, _: usize, _: [u8; 3]) -> bool {
        true
    }
    fn pitch(&mut self, _: f32) {}
    fn gate(&mut self, _: bool) {}
}

#[cfg(test)]
mod tests;
