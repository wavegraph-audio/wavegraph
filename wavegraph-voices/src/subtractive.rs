mod shape;

use crate::{Adsr, Pwm, PwmRate, Tuning, filter::LowPass, render_mono_events, sine_q15};
use shape::Shape;
use wavegraph_core::{Port, Process, ProcessContext, midi::Note, sample::FromSample};
use wavegraph_envelopes::adsr::{Envelope, Timing};

/// The four oscillator shapes from the FM-1 waveform demo.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Waveform {
    /// Quarter-wave lookup table with linear interpolation.
    #[default]
    Sine,
    /// Linear rising and falling ramps.
    Triangle,
    /// A rising ramp.
    Sawtooth,
    /// A square wave with a 50% duty cycle.
    Square,
}

impl Waveform {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The 16-bit ramp and triangle intermediates fit in i32."
    )]
    fn sample(self, phase: u32) -> i32 {
        let ramp = i32::from((phase >> 16) as u16);
        match self {
            Self::Sawtooth => ramp - 32768,
            Self::Square => {
                if phase < 1 << 31 {
                    32767
                } else {
                    -32767
                }
            }
            Self::Triangle => 32767 - (2 * ramp - 65535).abs(),
            Self::Sine => sine_q15(phase),
        }
    }
}

/// Envelope that opens the low-pass filter above its base cutoff.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FilterEnvelopeSource {
    /// Share the live amplitude contour, before strike velocity is applied.
    #[default]
    Amp,
    /// Use the independently timed filter ADSR.
    Filter,
}

/// Control messages for the voice's single inlet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SubtractiveMessage {
    /// Select an oscillator shape while retaining its phase.
    Waveform(Waveform),
    /// Adjust oscillator shape from 0 (the original waveform) to 100 percent.
    /// For a square this sets the narrowest duty cycle, from 50% to 12.5%.
    OscillatorShape(u8),
    /// Sweep the square from 50% duty to the shape setting and back.
    /// [`PwmRate::OFF`] restores the fixed width. Other waveforms ignore
    /// the sweep but keep its clock running, even through rests.
    PwmRate(PwmRate),
    /// Set the four-pole low-pass cutoff in Hz. Zero selects 1 Hz.
    /// Values at or above Nyquist open the filter fully.
    CutoffHz(u16),
    /// Set the post-filter amplitude envelope, including during a note or its release.
    VcaEnvelope(Adsr),
    /// Set the independent filter ADSR, including during a note or its release.
    FilterEnvelope(Adsr),
    /// Select the contour for cutoff modulation. Defaults to the amp ADSR.
    FilterEnvelopeSource(FilterEnvelopeSource),
    /// Set the positive sweep depth in percent, clamped to 0..=100. Zero (the
    /// default) keeps the base cutoff. At 100 a peak envelope fully opens the filter.
    FilterEnvelopeDepth(u8),
    /// Play the given MIDI note. Velocity is clamped to 127. Zero releases
    /// the matching note. Note numbers outside 0..=127 are ignored.
    NoteOn {
        /// MIDI note number.
        note: u8,
        /// MIDI strike velocity.
        velocity: u8,
    },
    /// Release the matching note. A release for an older note is ignored.
    NoteOff(u8),
}

/// A phase-continuous oscillator, four-pole low-pass filter and amp and filter envelopes
/// with a message inlet and mono signal outlet. Starts silent with a sine wave,
/// a fully open filter and [`Adsr::GATE`]. Cloning copies the complete voice state.
#[derive(Clone, Debug)]
pub struct SubtractiveVoice<'a> {
    tuning: &'a Tuning,
    waveform: Waveform,
    shape: Shape,
    pwm: Pwm,
    filter: LowPass,
    amp: Contour,
    filter_env: Contour,
    filter_source: FilterEnvelopeSource,
    note: u8,
    velocity: u8,
    suspend_idle: bool,
    phase: u32,
    step: u32,
}

#[derive(Clone, Debug)]
struct Contour {
    envelope: Envelope,
    timing: Timing,
}

impl Contour {
    const fn new(sample_period: f32) -> Self {
        Self {
            envelope: Envelope::IDLE,
            timing: Adsr::GATE.at_sample_period(sample_period),
        }
    }

    fn set_adsr(&mut self, adsr: Adsr, sample_period: f32) {
        let timing = adsr.at_sample_period(sample_period);
        self.envelope.retime(&self.timing, &timing);
        self.timing = timing;
    }
}

impl<'a> SubtractiveVoice<'a> {
    /// Create a voice using a precomputed tuning table.
    #[must_use]
    pub const fn new(tuning: &'a Tuning) -> Self {
        Self {
            tuning,
            waveform: Waveform::Sine,
            shape: Shape::NEUTRAL,
            pwm: Pwm::STOPPED,
            filter: LowPass::OPEN,
            amp: Contour::new(tuning.sample_period()),
            filter_env: Contour::new(tuning.sample_period()),
            filter_source: FilterEnvelopeSource::Amp,
            note: 69,
            velocity: 0,
            suspend_idle: false,
            phase: 0,
            step: tuning.phase_step(69),
        }
    }

    /// Skip oscillator and filter rendering once both released envelopes finish.
    /// The free-running oscillator phase still advances between notes.
    #[must_use]
    pub const fn with_idle_suspension(mut self) -> Self {
        self.suspend_idle = true;
        self
    }

    /// Apply a note or control at the current sample, before rendering
    /// the next span. A voice bank can send events directly to its voices.
    pub fn apply(&mut self, message: SubtractiveMessage) {
        match message {
            SubtractiveMessage::Waveform(shape) => self.set_waveform(shape),
            SubtractiveMessage::OscillatorShape(percent) => self.set_shape(percent),
            SubtractiveMessage::PwmRate(rate) => self.set_pwm_rate(rate),
            SubtractiveMessage::CutoffHz(hz) => self.set_cutoff_hz(hz),
            SubtractiveMessage::VcaEnvelope(adsr) => self.set_amp_envelope(adsr),
            SubtractiveMessage::FilterEnvelope(adsr) => self.set_filter_envelope(adsr),
            SubtractiveMessage::FilterEnvelopeSource(source) => self.set_filter_source(source),
            SubtractiveMessage::FilterEnvelopeDepth(depth) => self.set_filter_depth(depth),
            SubtractiveMessage::NoteOff(note) => self.release(note),
            SubtractiveMessage::NoteOn {
                note: number,
                velocity,
            } => self.strike(Note { number, velocity }),
        }
    }

    /// Change the oscillator waveform without resetting its phase.
    pub fn set_waveform(&mut self, waveform: Waveform) {
        self.waveform = waveform;
    }

    /// Set the oscillator shape as a percentage.
    pub fn set_shape(&mut self, percent: u8) {
        self.shape = Shape::new(percent);
    }

    /// Change the sweep speed without restarting the pulse-width cycle.
    pub fn set_pwm_rate(&mut self, rate: PwmRate) {
        // The clock expects cycles per second. Each detent stores tenths of a hertz.
        self.pwm.set_rate(
            f32::from(rate.tenths_hz()) * 0.1,
            self.tuning.sample_period(),
        );
    }

    /// Set the base cutoff in hertz before envelope modulation.
    pub fn set_cutoff_hz(&mut self, hz: u16) {
        self.filter.set_cutoff(hz, self.tuning.sample_period());
    }

    /// Retime the amplitude contour at its current level.
    pub fn set_amp_envelope(&mut self, adsr: Adsr) {
        self.amp.set_adsr(adsr, self.tuning.sample_period());
    }

    /// Retime the independent filter contour at its current level.
    pub fn set_filter_envelope(&mut self, adsr: Adsr) {
        self.filter_env.set_adsr(adsr, self.tuning.sample_period());
    }

    /// Select which running contour modulates the filter.
    pub fn set_filter_source(&mut self, source: FilterEnvelopeSource) {
        self.filter_source = source;
    }

    /// Set the positive cutoff sweep depth as a percentage.
    pub fn set_filter_depth(&mut self, depth: u8) {
        self.filter.set_depth(depth);
    }

    /// Release both envelopes only if the key still owns this voice.
    pub fn release(&mut self, note: u8) {
        if self.note == note {
            self.amp.envelope.gate_off(&self.amp.timing);
            self.filter_env.envelope.gate_off(&self.filter_env.timing);
        }
    }

    /// Play a MIDI note. A raw zero-velocity strike releases the key.
    pub fn strike(&mut self, key: Note) {
        let Note {
            number: note,
            velocity,
        } = key;
        if velocity == 0 {
            self.release(note);
        } else if note < 128 {
            // Keep the phase for legato. A zero step means the tuning
            // table cannot represent this pitch, so mute the oscillator.
            let step = self.tuning.phase_step(note);
            self.note = note;
            self.step = step;
            self.amp.envelope.gate_on(&self.amp.timing);
            self.filter_env.envelope.gate_on(&self.filter_env.timing);
            self.velocity = if step == 0 { 0 } else { velocity.min(127) };
        }
    }

    /// Render an event-free span. With idle suspension enabled, a voice whose
    /// two envelopes have finished advances its phase and cutoff slew, leaves
    /// the buffer untouched and returns `false`. Otherwise it writes every
    /// sample and returns `true`.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "The velocity product fits in i32. The scaled Q23 level fits exactly in f32 and envelope gain is in 0..=1."
    )]
    pub fn render_if_active<S: FromSample<i32>>(&mut self, output: &mut [S]) -> bool {
        if self.suspend_idle && self.amp.envelope.is_idle() && self.filter_env.envelope.is_idle() {
            // Only the low 32 bits of elapsed frames affect the wrapping oscillator.
            self.phase = self
                .phase
                .wrapping_add(self.step.wrapping_mul(output.len() as u32));
            self.filter.skip_silent(output.len());
            self.pwm.advance(output.len());
            return false;
        }

        // Only a moving pulse needs a clock reading at every sample.
        // Skip the same time in one step when another waveform is selected.
        let moving = self.waveform == Waveform::Square && self.pwm.is_moving();
        if !moving {
            self.pwm.advance(output.len());
        }
        for sample in output {
            // Preserve the FM-1 demo's Q23 level (about -24 dBFS at full velocity).
            let oscillator = if moving {
                self.shape.pulse(self.phase, self.pwm.tick())
            } else {
                self.shape.sample(self.waveform, self.phase)
            } << 8;
            let amp = self.amp.envelope.advance(&self.amp.timing);
            // Both contours track the note through live source changes.
            let independent = self.filter_env.envelope.advance(&self.filter_env.timing);
            let modulation = match self.filter_source {
                FilterEnvelopeSource::Amp => amp,
                FilterEnvelopeSource::Filter => independent,
            };
            let filtered = self.filter.process(oscillator, modulation);
            let q23 = (filtered * i32::from(self.velocity)) >> 11;
            *sample = S::from_sample(((q23 as f32 * amp) as i32) << 8);
            self.phase = self.phase.wrapping_add(self.step);
        }
        true
    }

    /// Render a complete event-free span, writing silence while suspended.
    /// Mixers can use [`Self::render_if_active`] to skip that write.
    pub fn render<S: FromSample<i32>>(&mut self, output: &mut [S]) {
        if !self.render_if_active(output) {
            output.fill_with(|| S::from_sample(0));
        }
    }
}

impl<S: FromSample<i32>> Process<SubtractiveMessage, S> for SubtractiveVoice<'_> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, SubtractiveMessage, S>) {
        render_mono_events(self, cx, Self::apply, Self::render);
    }
}
