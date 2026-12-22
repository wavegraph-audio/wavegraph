//! Rust side of the patch. Only the boundary translates to the existing
//! voice's protocol. The two controls have the same underlying representation.

use wavegraph_core::midi::Note;
use wavegraph_voices::{Adsr, SubtractiveMessage as Message, SubtractiveVoice};

#[derive(Clone, Copy)]
pub struct Hz(pub u16);

#[derive(Clone, Copy)]
pub struct Millis(pub u16);

pub fn pluck(decay: Millis) -> Adsr {
    Adsr {
        attack_us: 1_500,
        // The ADSR takes microseconds. Widen before scaling so every
        // possible millisecond value fits, including 65,535 ms.
        decay_us: u32::from(decay.0) * 1_000,
        sustain_percent: 35,
        release_us: 20_000,
    }
}

pub fn strike(voice: &mut SubtractiveVoice<'_>, note: Note) {
    voice.apply(Message::NoteOn {
        note: note.number,
        velocity: note.velocity,
    });
}

pub fn release(voice: &mut SubtractiveVoice<'_>, note: u8) {
    voice.apply(Message::NoteOff(note));
}

pub fn cutoff(voice: &mut SubtractiveVoice<'_>, hz: Hz) {
    voice.apply(Message::CutoffHz(hz.0));
}

pub fn amp(voice: &mut SubtractiveVoice<'_>, envelope: Adsr) {
    voice.apply(Message::VcaEnvelope(envelope));
}

pub fn filter(voice: &mut SubtractiveVoice<'_>, envelope: Adsr) {
    voice.apply(Message::FilterEnvelope(envelope));
}
