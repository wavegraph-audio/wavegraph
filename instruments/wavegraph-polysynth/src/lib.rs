#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod bank;
mod keyboard;

pub use bank::{VoiceBank, VoiceState};
use core::array;
pub use keyboard::{Chord, Keyboard, VoiceMode};
use wavegraph_core::{Event, Port, Process, ProcessContext};
use wavegraph_monosynth::Monosynth;
pub use wavegraph_monosynth::{
    Adsr, FilterEnvelopeSource, FourPoleLowPass, Message, Tuning, Waveform,
};
use wavegraph_sample::{FromSample, I24};

/// Render a mono instrument between sample-accurate control events.
///
/// Events at the same frame run in input order. The renderer receives
/// empty spans too, including before a frame-zero event.
///
/// # Panics
/// Panics if the first output is missing, the events are out of order,
/// or an event falls beyond the end of the output.
#[inline]
pub fn render_mono_events<I, M: Copy, S>(
    instrument: &mut I,
    cx: &mut ProcessContext<'_, '_, M, S>,
    apply: impl Fn(&mut I, M),
    render: impl Fn(&mut I, &mut [S]),
) {
    let output = &mut cx.outputs[0];
    let mut start = 0;
    for event in cx.events {
        render(instrument, &mut output[start..event.frame]);
        apply(instrument, event.message);
        start = event.frame;
    }
    render(instrument, &mut output[start..]);
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    voice: usize,
    key: VoiceState,
}

/// A bank of independent monosynth voices with one message inlet and one mono outlet.
/// The voice count is fixed at compile time. A zero-voice bank renders silence.
#[derive(Clone, Debug)]
pub struct Polysynth<'a, const VOICES: usize> {
    tuning: &'a Tuning,
    voices: [Monosynth<'a>; VOICES],
    // Reorder the small slots without moving oscillator and filter state.
    bank: VoiceBank<Slot, VOICES>,
}

#[cfg(feature = "ui")]
impl<const VOICES: usize> wavegraph_ui::Colorable for Polysynth<'_, VOICES> {
    const COLOR_SCHEME: wavegraph_ui::ColorScheme = Monosynth::COLOR_SCHEME;
}

impl<'a, const VOICES: usize> Polysynth<'a, VOICES> {
    /// Create silent voices borrowing the same tuning table.
    #[must_use]
    pub fn new(tuning: &'a Tuning) -> Self {
        Self::from_voice(tuning, Monosynth::new(tuning))
    }

    /// Create voices that suspend oscillator and filter processing while idle, retaining phase.
    #[must_use]
    pub fn new_with_idle_suspension(tuning: &'a Tuning) -> Self {
        Self::from_voice(tuning, Monosynth::new(tuning).with_idle_suspension())
    }

    fn from_voice(tuning: &'a Tuning, voice: Monosynth<'a>) -> Self {
        Self {
            tuning,
            voices: array::from_fn(|_| voice.clone()),
            bank: VoiceBank::new(array::from_fn(|voice| Slot {
                voice,
                key: VoiceState::Idle,
            })),
        }
    }

    fn apply(&mut self, message: Message) {
        match message {
            Message::NoteOff(note) | Message::NoteOn { note, velocity: 0 } => {
                if let Some(i) = self
                    .bank
                    .slots()
                    .iter()
                    .position(|s| s.key == VoiceState::Held(note))
                {
                    // This instrument steals tails in key-up order.
                    let slot = self.bank.promote(i);
                    slot.key = VoiceState::Released(note);
                    send(&mut self.voices[slot.voice], Message::NoteOff(note));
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
                    send(voice, Message::NoteOff(old));
                }
                send(voice, message);
            }
            control => {
                for voice in &mut self.voices {
                    send(voice, control);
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

fn send(voice: &mut Monosynth<'_>, message: Message) {
    voice.process(&mut ProcessContext::<_, I24> {
        frames: 0,
        inputs: &[],
        outputs: &mut [&mut []],
        events: &[Event {
            frame: 0,
            port: 0,
            message,
        }],
        emit: &mut Err,
    });
}
