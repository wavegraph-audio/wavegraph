#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod patch;
#[cfg(feature = "ui")]
mod ui;

pub use patch::{Patch, Ratio};
pub use wavegraph_core::Tuning;
use wavegraph_core::sample::FromSample;
use wavegraph_core::{Port, Process, ProcessContext, midi::Note};
pub use wavegraph_envelopes::adsr::{Adsr, Shape, Time};
use wavegraph_envelopes::adsr::{Envelope, Timing};
pub use wavegraph_voices::VoiceMode;
use wavegraph_voices::keyboard::{KeyAction, KeyEvent, Keyboard};
use wavegraph_voices::{FeedbackSine, SineOperator, VoiceBank, VoiceState};

/// Maximum number of simultaneous notes, including release tails.
pub use wavegraph_voices::keyboard::POLYPHONY;

/// Frame-timed controls on inlet zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    /// Strike a MIDI note. Zero velocity releases the note.
    NoteOn {
        /// MIDI note number.
        note: u8,
        /// Strike velocity, clamped to 127.
        velocity: u8,
    },
    /// Release a matching note.
    NoteOff(u8),
    /// Apply sound parameters to held and future notes.
    Patch(Patch),
    /// Change the allocation of the four voices and revoice held keys.
    VoiceMode(VoiceMode),
}

#[derive(Clone, Copy, Debug)]
struct Voice {
    note: Note,
    carrier: SineOperator,
    step: u32,
    modulator: FeedbackSine,
    mod_step: u32,
    depth: f32,
    gain: f32,
    envelopes: [Envelope; 3], // carrier level, modulator level, common pitch
}

impl Voice {
    const EMPTY: Self = Self {
        note: Note {
            number: 0,
            velocity: 0,
        },
        carrier: SineOperator::ZERO,
        step: 0,
        modulator: FeedbackSine::ZERO,
        mod_step: 0,
        depth: 0.0,
        gain: 0.0,
        envelopes: [Envelope::IDLE; 3],
    };

    fn state(&self) -> VoiceState {
        VoiceState::from_envelope(self.note.number, &self.envelopes[0])
    }

    fn strike(
        &mut self,
        note: Note,
        step: u32,
        patch: Patch,
        pitch_span: f32,
        timing: &[Timing; 3],
    ) {
        *self = Self {
            note,
            step,
            gain: f32::from(note.velocity) / (127.0 * 4.0 * 32768.0),
            ..Self::EMPTY
        };
        self.tune_modulator(patch, pitch_span);
        for (envelope, timing) in self.envelopes.iter_mut().zip(timing) {
            envelope.gate_on(timing);
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "Phase increments need only relative precision for the index limit."
    )]
    fn tune_modulator(&mut self, patch: Patch, pitch_span: f32) {
        self.mod_step = patch.ratio.step(self.step);
        // Taper depth in the upper register as the first upper sideband approaches Nyquist.
        let headroom = if self.mod_step == 0 {
            self.modulator.clear_history();
            0.0
        } else {
            ((2_147_483_648.0 / (1.0 + pitch_span.max(0.0)) - self.step as f32)
                / self.mod_step as f32
                - 1.0)
                .max(0.0)
        };
        let touch = 0.2 + 0.8 * f32::from(self.note.velocity) / 127.0;
        let radians = f32::from(patch.index.min(127)) * (5.0 / 127.0) * touch;
        // Q15 modulator output times depth gives the phase offset in 16-bit turns.
        self.depth = radians.min(headroom) / core::f32::consts::PI;
    }

    /// Evaluate the fused graph for one key. Each ADSR and oscillator owns
    /// its state, so the graph can share their results without advancing twice.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Q15 samples fit f32. Phase counts truncate toward zero at the original fixed-point boundaries."
    )]
    fn sample(&mut self, timing: &[Timing; 3], pitch_span: f32, feedback: i32) -> f32 {
        let [amp_env, index_env, pitch_env] = &mut self.envelopes;
        let mut volume = || amp_env.advance(&timing[0]);
        let mut brightness = || index_env.advance(&timing[1]);
        let mut pitch = || pitch_env.advance(&timing[2]);

        // Scale both increments by the same pitch ratio. A zero bend
        // must preserve every bit of the original 32-bit phase step.
        let bend = |level: f32| level * pitch_span;
        let step = |base: u32, bend: f32| {
            if bend == 0.0 {
                base
            } else {
                (base as f32 * (1.0 + bend)) as u32
            }
        };
        let carrier_step = |bend| step(self.step, bend);
        let mod_step = |bend| step(self.mod_step, bend);

        // One radian is 1/(2*pi) turns. For a Q15 sine, multiplying by
        // the index in radians divided by pi gives counts of 2^-16 turns.
        // Truncate there before shifting into the oscillator's 32-bit phase.
        let mut modulate = |step, phase| self.modulator.tick(step, phase, feedback);
        let offset = |sample: i32, level: f32| {
            let index = level * self.depth;
            ((sample as f32 * index) as i32).wrapping_shl(16)
        };

        // At half a turn per frame the carrier reaches Nyquist. Mute its
        // output but keep the oscillator clocks running through the bend.
        let amplify = |sample: i32, level: f32, step: u32| {
            if step < 1 << 31 {
                sample as f32 * self.gain * level
            } else {
                0.0
            }
        };
        include!(concat!(env!("OUT_DIR"), "/voice.rs"))
    }

    fn release(&mut self, timing: &[Timing; 3]) {
        for (envelope, timing) in self.envelopes.iter_mut().zip(timing) {
            envelope.gate_off(timing);
        }
    }
}

/// Four voices, each with a sine carrier and a self-modulating sine modulator.
#[derive(Debug)]
pub struct Fm<'a> {
    tuning: &'a Tuning,
    patch: Patch,
    timing: [Timing; 3],
    pitch_span: f32,
    feedback: i32,
    keyboard: Keyboard,
    voices: VoiceBank<Voice, POLYPHONY>,
}

impl<'a> Fm<'a> {
    /// Start silent with the Tine EP patch at the tuning table's sample rate.
    #[must_use]
    pub fn new(tuning: &'a Tuning) -> Self {
        let patch = Patch::TINE;
        Self {
            tuning,
            patch,
            timing: [patch.carrier, patch.modulator, patch.pitch]
                .map(|shape| shape.adsr().at_sample_period(tuning.sample_period())),
            pitch_span: patch::pitch_span(patch.pitch_cents),
            feedback: Self::feedback(patch),
            keyboard: Keyboard::EMPTY,
            voices: VoiceBank::new([Voice::EMPTY; POLYPHONY]),
        }
    }

    fn feedback(patch: Patch) -> i32 {
        i32::from(patch.feedback.min(127)) << 8
    }

    fn set_patch(&mut self, patch: Patch) {
        for (i, (old, new)) in [
            (self.patch.carrier, patch.carrier),
            (self.patch.modulator, patch.modulator),
            (self.patch.pitch, patch.pitch),
        ]
        .into_iter()
        .enumerate()
        {
            if old != new {
                let timing = new.adsr().at_sample_period(self.tuning.sample_period());
                for v in self.voices.slots_mut() {
                    v.envelopes[i].retime(&self.timing[i], &timing);
                }
                self.timing[i] = timing;
            }
        }
        if (patch.ratio, patch.index, patch.pitch_cents)
            != (self.patch.ratio, self.patch.index, self.patch.pitch_cents)
        {
            self.pitch_span = patch::pitch_span(patch.pitch_cents);
            for v in self
                .voices
                .slots_mut()
                .iter_mut()
                .filter(|v| !v.envelopes[0].is_idle())
            {
                v.tune_modulator(patch, self.pitch_span);
            }
        }
        self.feedback = Self::feedback(patch);
        self.patch = patch;
    }

    fn revoice(&mut self, retune: bool) {
        for (i, voice) in self.voices.slots_mut().iter_mut().enumerate() {
            if let Some((note, step)) = self.keyboard.tuned_voice(i, self.tuning) {
                if retune && voice.envelopes[0].is_gated() {
                    voice.step = step;
                    voice.tune_modulator(self.patch, self.pitch_span);
                } else {
                    voice.strike(note, step, self.patch, self.pitch_span, &self.timing);
                }
            } else {
                voice.release(&self.timing);
            }
        }
    }

    fn apply(&mut self, message: Message) {
        match message {
            Message::Patch(patch) => self.set_patch(patch),
            Message::VoiceMode(mode) => self.apply_key(KeyEvent::Mode(mode)),
            Message::NoteOff(note) => self.apply_key(KeyEvent::Off(note)),
            Message::NoteOn { note, velocity } => self.apply_key(KeyEvent::On { note, velocity }),
        }
    }

    /// Apply a shared keyboard gesture at the current frame.
    pub fn apply_key(&mut self, event: KeyEvent) {
        match self.keyboard.apply(event, self.tuning) {
            KeyAction::Ignore => {}
            KeyAction::Revoice { retune } => self.revoice(retune),
            KeyAction::Release(note) => {
                for voice in self.voices.slots_mut() {
                    if voice.note.number == note {
                        voice.release(&self.timing);
                    }
                }
            }
            KeyAction::Assign(note, step) => {
                if let Some(voice) = self.voices.assign(note.number, Voice::state) {
                    voice.strike(note, step, self.patch, self.pitch_span, &self.timing);
                }
            }
        }
    }

    fn render<S: FromSample<f32>>(&mut self, output: &mut [S]) {
        let voices = self
            .voices
            .sounding_prefix_mut(|v| !v.envelopes[0].is_idle());
        if voices.is_empty() {
            output.fill_with(|| S::from_sample(0.0));
            return;
        }
        for sample in output {
            let mut sum = 0.0;
            for v in &mut *voices {
                if !v.envelopes[0].is_idle() {
                    sum += v.sample(&self.timing, self.pitch_span, self.feedback);
                }
            }
            *sample = S::from_sample(sum);
        }
    }
}

impl<S: FromSample<f32>> Process<Message, S> for Fm<'_> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, S>) {
        wavegraph_voices::render_mono_events(self, cx, Self::apply, Self::render);
    }
}
