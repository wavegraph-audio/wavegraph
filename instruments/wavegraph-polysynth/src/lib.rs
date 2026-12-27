#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

use core::array;
use wavegraph_core::{
    Port, Process, ProcessContext,
    sample::{FromSample, I24},
};
use wavegraph_voices::SubtractiveVoice;
pub use wavegraph_voices::{
    Adsr, Chord, FilterEnvelopeSource, FourPoleLowPass, Keyboard, PwmRate,
    SubtractiveMessage as Message, Tuning, VoiceBank, VoiceMode, VoiceState, Waveform,
    render_mono_events,
};

mod patch {
    include!(concat!(env!("OUT_DIR"), "/subtractive.rs"));
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    voice: usize,
    key: VoiceState,
}

/// A bank of independent subtractive voices with one message inlet and one mono outlet.
/// The voice count is fixed at compile time. A zero-voice bank renders silence.
#[derive(Clone, Debug)]
pub struct Polysynth<'a, const VOICES: usize> {
    tuning: &'a Tuning,
    voices: [SubtractiveVoice<'a>; VOICES],
    // Reorder the small slots without moving oscillator and filter state.
    bank: VoiceBank<Slot, VOICES>,
}

#[cfg(feature = "ui")]
impl<const VOICES: usize> wavegraph_ui::Colorable for Polysynth<'_, VOICES> {
    const COLOR_SCHEME: wavegraph_ui::ColorScheme = wavegraph_ui::ColorScheme::SUBTRACTIVE;
}

impl<'a, const VOICES: usize> Polysynth<'a, VOICES> {
    /// Create silent voices borrowing the same tuning table.
    #[must_use]
    pub fn new(tuning: &'a Tuning) -> Self {
        Self::from_voice(tuning, SubtractiveVoice::new(tuning))
    }

    /// Create voices that suspend oscillator and filter processing while idle, retaining phase.
    #[must_use]
    pub fn new_with_idle_suspension(tuning: &'a Tuning) -> Self {
        Self::from_voice(tuning, SubtractiveVoice::new(tuning).with_idle_suspension())
    }

    fn from_voice(tuning: &'a Tuning, voice: SubtractiveVoice<'a>) -> Self {
        Self {
            tuning,
            voices: array::from_fn(|_| voice.clone()),
            bank: VoiceBank::new(array::from_fn(|voice| Slot {
                voice,
                key: VoiceState::Idle,
            })),
        }
    }

    /// Apply a key or patch change at the current sample. Hosts that split
    /// rendering at event boundaries can send each message directly before
    /// the next span, in the same order as the event inlet.
    pub fn apply(&mut self, message: Message) {
        match message {
            Message::NoteOff(note) | Message::NoteOn { note, velocity: 0 } => {
                if let Some(slot) = self
                    .bank
                    .promote_matching(|s| s.key == VoiceState::Held(note))
                {
                    slot.key = VoiceState::Released(note);
                    patch::apply(&mut self.voices[slot.voice], Message::NoteOff(note));
                }
            }
            Message::NoteOn { note, .. } => {
                if self.tuning.phase_step(note) == 0 {
                    return;
                }
                let Some(slot) = self.bank.assign(note, |s| s.key) else {
                    return;
                };
                let previous = core::mem::replace(&mut slot.key, VoiceState::Held(note));
                let voice = &mut self.voices[slot.voice];
                if let VoiceState::Held(old) = previous {
                    // Lower the gate so this strike starts a fresh attack.
                    patch::apply(voice, Message::NoteOff(old));
                }
                patch::apply(voice, message);
            }
            control => {
                for voice in &mut self.voices {
                    patch::apply(voice, control);
                }
            }
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Each of the 128 MIDI pitches owns at most one sounding I24 voice, including release tails."
    )]
    fn render<S: FromSample<i32>>(&mut self, output: &mut [S]) {
        // Stack use is independent of both polyphony and the host's block size.
        const FRAMES: usize = 32;
        let mut samples = [I24::SILENCE; FRAMES];
        for block in output.chunks_mut(FRAMES) {
            let mut mix = [0_i32; FRAMES];
            let samples = &mut samples[..block.len()];
            for voice in &mut self.voices {
                if !voice.render_if_active(samples) {
                    continue;
                }
                for (sum, sample) in mix.iter_mut().zip(&*samples) {
                    *sum += sample.inner();
                }
            }
            for (dst, sum) in block.iter_mut().zip(mix) {
                *dst = S::from_sample(I24::from_pcm_i32(sum).inner() << 8);
            }
        }
    }
}

impl<S: FromSample<i32>, const VOICES: usize> Process<Message, S> for Polysynth<'_, VOICES> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, S>) {
        render_mono_events(self, cx, Self::apply, Self::render);
    }
}
