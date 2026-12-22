//! Building a drum sound from a strike, a vibrating body, and a noise source.
//!
//! What happens if you hit a drum while it is still ringing? A
//! [`DampedResonator`] keeps its phase and adds the new strike to the old motion.
//! The [worked example](DampedResonator#striking-a-ringing-body) shows how
//! the same positive pulse can double a tone or silence it. This is the body
//! used by the [WaveGraph 808 kick and snare][kit]. The [909 kick][kick]
//! restarts a [`SweptTone`] at a rising zero crossing. Its pitch can fall
//! while its amplitude holds steady. The [909 snare][snare] uses two
//! [`RoundedTriangle`] oscillators to give its shell two pitches.
//!
//! For an unpitched source, [`LfsrNoise`] produces a repeatable sequence of
//! positive and negative pulses. The 808 snare shapes this into the sound of
//! the wires. Its clap uses a [`BandPass`] to pick out a band of that noise,
//! then opens and closes an envelope several times on a single strike.
//! [`ClapBursts`] times those openings. Each kit sets its own spacing and
//! uses [`Clock::decay`] to set how quickly the sound fades between them.
//!
//! [kit]: https://docs.rs/wavegraph-808/latest/wavegraph_808/
//! [kick]: https://docs.rs/wavegraph-909/latest/wavegraph_909/struct.BassDrum.html
//! [snare]: https://docs.rs/wavegraph-909/latest/wavegraph_909/struct.SnareDrum.html

use wavegraph_core::sample::FromSample;
use wavegraph_core::{Port, Process, ProcessContext};

mod timing;
pub use timing::{ClapBursts, Clock};

/// Two-pole state-variable band-pass for coloring a percussion source.
///
/// ## From two integrators to one sample
///
/// Imagine a filter with three outputs. The high-pass output is what remains
/// when the low-pass signal and some band-pass feedback are subtracted from
/// the input. Integrating the high-pass gives the band-pass. Integrating
/// once more gives the low-pass. For one sample `x`, those relationships are
///
/// ```text
/// high = x - low - band / Q
/// band = s_band + g * high
/// low  = s_low  + g * band
/// ```
///
/// `s_band` and `s_low` are the two integrators' saved contributions from
/// the previous frame. The three current outputs depend on each other.
/// Substitution gives `band = (s_band + g * (x - s_low)) / (1 + g/Q + g*g)`.
/// [`new`](Self::new) folds the denominator and powers of `g` into three
/// coefficients. [`next_frame`](Self::next_frame) can then solve for both
/// outputs using only adds and multiplies.
///
/// A trapezoidal integrator uses half a step on either side of a sample.
/// Saving `2 * band - s_band` carries the other half of this frame's step
/// into the next one. The low-pass state follows the same rule. For a
/// constant input the low-pass eventually holds that input, leaving zero
/// band-pass output. Noise and square waves keep exciting the passband.
///
/// `Q` sets the damping through the feedback term `band / Q`. Tuning uses
/// `g = pi * hz / sample_rate`, the small-angle approximation to the
/// prewarped coefficient `tan(pi * hz / sample_rate)`. The realized center
/// frequency is therefore `atan(g) * sample_rate / pi`. It lies close to
/// the requested frequency well below Nyquist and increasingly below it as
/// the requested frequency rises.
#[derive(Clone, Copy, Debug)]
pub struct BandPass {
    band: f32,
    low: f32,
    a1: f32,
    a2: f32,
    a3: f32,
}

impl BandPass {
    /// Construct at rest with a positive sample rate, nominal center frequency
    /// (both in Hz), and quality factor `q`.
    #[must_use]
    pub fn new(sample_rate: f32, hz: f32, q: f32) -> Self {
        let g = core::f32::consts::PI * hz / sample_rate;
        let a1 = 1.0 / (1.0 + g * (g + 1.0 / q));
        let a2 = g * a1;

        Self {
            band: 0.0,
            low: 0.0,
            a1,
            a2,
            a3: g * a2,
        }
    }

    /// Advance both integrators and return the band-pass output.
    #[inline(always)]
    pub fn next_frame(&mut self, sample: f32) -> f32 {
        // Solve the simultaneous filter equations using both old states.
        let input = sample - self.low;
        let band = self.a1 * self.band + self.a2 * input;
        let low = self.low + self.a2 * self.band + self.a3 * input;

        // Complete the two trapezoidal steps before accepting another sample.
        self.band = 2.0 * band - self.band;
        self.low = 2.0 * low - self.low;
        band
    }

    /// Clear the filter memory while retaining its tuning.
    pub fn clear(&mut self) {
        self.band = 0.0;
        self.low = 0.0;
    }
}

/// A two-state oscillator that rings after a pulse.
///
/// ## Following one sample
///
/// Think of `x` and `y` as two views of the same oscillation, roughly a
/// quarter-cycle apart at small steps. A strike adds to `x`. The audible
/// output is `y`. With angular step `k = angular_step * pitch` and per-frame
/// damping `d`, [`next_frame`](Self::next_frame) computes
///
/// ```text
/// y_step = y + k * x
/// x_next = d * (x - k * y_step)
/// y_next = d * y_step
/// ```
///
/// The second line uses the *new* value of `y`. That order matters. At a
/// constant `0 < k < 2`, the undamped update has determinant one and trace
/// `2 - k*k`. Its poles rotate by `2 * asin(k/2)` radians per frame,
/// approximately `k` for small steps. Multiplying both states by `d` makes
/// the ringing amplitude fall by a factor of `d^n` over `n` frames at
/// fixed pitch. Each caller supplies its own pitch, damping, and drive.
/// The state variables describe the oscillation as a whole.
///
/// ## Striking a ringing body
///
/// [`excite`](Self::excite) adds a signed pulse to the existing `x` and
/// leaves `y` alone. At the same phase a second pulse reinforces the first.
/// Half a cycle later it can cancel the motion. Pick `k = 1` and `d = 1`
/// to see both outcomes with a cycle of exactly six samples.
///
/// ```
/// use wavegraph_voices::percussion::DampedResonator;
///
/// let mut body = DampedResonator::new(1.0, 1.0);
/// body.excite(1.0, 2.0);
/// for _ in 0..3 {
///     body.next_frame(1.0);
/// }
///
/// let mut half_cycle = body;
/// half_cycle.excite(1.0, 2.0);
/// assert!(half_cycle.is_quiet(0.001));
///
/// for _ in 0..3 {
///     body.next_frame(1.0);
/// }
/// body.excite(1.0, 2.0);
/// assert_eq!(body.next_frame(1.0), 2.0);
/// ```
#[derive(Clone, Copy, Debug)]
pub struct DampedResonator {
    x: f32,
    y: f32,
    step: f32,
    decay: f32,
}

impl DampedResonator {
    /// Start at rest. The nominal angular step is `TAU * hz / sample_rate`.
    /// The decay multiplies both components each frame (zero silences, one sustains).
    #[must_use]
    pub fn new(angular_step: f32, decay: f32) -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            step: angular_step,
            decay: decay.clamp(0.0, 1.0),
        }
    }

    /// Add a signed pulse, limiting the driven component to `±limit`.
    /// Use `f32::INFINITY` for linear excitation.
    #[inline]
    pub fn excite(&mut self, pulse: f32, limit: f32) {
        let limit = limit.max(0.0);
        self.x = (self.x + pulse).clamp(-limit, limit);
    }

    /// Change the per-frame decay multiplier while the resonator is ringing.
    #[inline]
    pub fn set_decay(&mut self, coefficient: f32) {
        self.decay = coefficient.clamp(0.0, 1.0);
    }

    /// Advance one frame at a multiple of the nominal pitch. At a fixed pitch
    /// the quadrature update is stable for `|angular_step * pitch| < 2`.
    #[inline]
    pub fn next_frame(&mut self, pitch: f32) -> f32 {
        let step = self.step * pitch;

        // Carry the new y into the x update. Apply damping once to each state.
        self.y += step * self.x;
        self.x = (self.x - step * self.y) * self.decay;
        self.y *= self.decay;
        self.y
    }

    /// Whether the sum of the absolute quadrature components is below `floor`.
    #[inline]
    #[must_use]
    pub fn is_quiet(&self, floor: f32) -> bool {
        self.x.abs() + self.y.abs() < floor
    }

    /// Silence both components immediately, preserving tuning and decay.
    #[inline]
    pub fn stop(&mut self) {
        self.x = 0.0;
        self.y = 0.0;
    }
}

/// Bipolar noise from a 32-bit Galois linear-feedback shift register.
///
/// The low bit is both this frame's output and the feedback switch. Shift
/// the register right one position. If the outgoing bit was one, toggle the
/// positions selected by `0x8020_0003`. Mapping the bit to `-1` or `+1`
/// gives a signal that a voice can filter and scale like an oscillator.
///
/// A zero register would shift to zero forever, so [`new`](Self::new)
/// substitutes one for a zero seed. A given seed reproduces the same
/// sequence. The 808 snare and clap each keep their own sequence and
/// advance it while sounding. Retriggering reopens the voice's envelope
/// at the next noise sample.
#[derive(Clone, Copy, Debug)]
pub struct LfsrNoise {
    state: u32,
}

impl LfsrNoise {
    /// Start a repeatable sequence. A zero seed selects the sequence for one.
    #[must_use]
    pub fn new(seed: u32) -> Self {
        Self { state: seed.max(1) }
    }

    /// Advance the register and return the outgoing bit as -1 or +1.
    #[inline]
    pub fn next_frame(&mut self) -> f32 {
        // Negating a one bit with wrapping arithmetic selects the entire mask.
        let bit = self.state & 1;
        self.state = (self.state >> 1) ^ (bit.wrapping_neg() & 0x8020_0003);
        if bit == 0 { -1.0 } else { 1.0 }
    }
}

/// Retrigger a percussion tone on the addressed frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strike {
    /// Initial frequency above the fundamental, in multiples of that fundamental.
    pub bend: f32,
    /// Number of frame updates that leave the amplitude at its initial value.
    pub hold_frames: u32,
}

/// A phase-reset oscillator with a rounded triangle waveform.
///
/// ## Rounding a triangle
///
/// Let `p` be phase in cycles. The triangle `t = 1 - 4 * abs(p - 0.5)`
/// rises from -1 to +1 in the first half-cycle and falls back in the second.
/// At each peak its slope changes sign abruptly. The cubic
/// `y = t * (1.5 - 0.5 * t * t)` preserves the zero crossings and peak
/// levels. Its slope with respect to `t` is `1.5 * (1 - t * t)`, so both
/// peaks have a horizontal tangent. Halfway up the positive ramp, for
/// example, a triangle value of 0.5 becomes 0.6875. This gives a sine-like
/// drum tone using only multiplies and adds after the triangle is formed.
///
/// A reset sets `phase` to 0.25, the rising zero crossing.
/// [`next_frame`](Self::next_frame) advances before reading the wave,
/// so the first sample is already partway up the ramp at ordinary drum pitches.
#[derive(Clone, Copy, Debug)]
pub struct RoundedTriangle {
    phase: f32,
    step: f32,
}

impl RoundedTriangle {
    /// Set the fundamental in cycles per sample (frequency / sample rate).
    #[must_use]
    pub fn new(cycles_per_sample: f32) -> Self {
        Self {
            phase: 0.25,
            step: cycles_per_sample.max(0.0),
        }
    }

    /// Restart at the rising zero crossing.
    pub fn reset(&mut self) {
        self.phase = 0.25;
    }

    /// Advance at the supplied multiple of the fundamental, limited to Nyquist.
    #[inline(always)]
    pub fn next_frame(&mut self, pitch: f32) -> f32 {
        // step is the resting frequency divided by the sample rate. A frame
        // advances by at most half a cycle, so wrapping takes one subtraction.
        self.phase += (self.step * pitch).clamp(0.0, 0.5);
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }

        let triangle = 1.0 - 4.0 * (self.phase - 0.5).abs();
        triangle * (1.5 - 0.5 * triangle * triangle)
    }
}

/// A monophonic one-shot with independent pitch and amplitude decays.
///
/// ## Pitch sweep and amplitude hold
///
/// A [`Strike`] resets the oscillator and opens its amplitude to one. Count
/// frames from `n = 0` at that strike. With fixed settings, the state used
/// to render frame `n` is
///
/// ```text
/// bend[n]  = initial_bend * pitch_decay^n
/// level[n] = amp_decay^max(0, n - hold_frames)
/// ```
///
/// The oscillator runs at `1 + bend[n]` times the resting frequency, up to
/// Nyquist. Its output is multiplied by `level[n] - floor` while
/// `level[n] > floor`. A higher floor cuts a decaying tail sooner. The
/// graph node uses 1/32768, and an embedding instrument can supply its own
/// cutoff.
///
/// The order matters. Each frame sounds at the current pitch and level,
/// then advances both envelopes. With a hold of one frame, the first frame
/// consumes the hold, the second initiates the decay, and the *third* uses
/// the reduced level. The pitch can already fall on the second frame.
///
/// Choose a resting period of sixteen frames so the phase is easy to follow.
/// The first step is four times normal, taking the oscillator from its
/// rising zero crossing to its positive peak. Setting `pitch_decay` to zero
/// removes the bend for the remaining frames.
///
/// ```
/// use wavegraph_voices::percussion::{Strike, SweptTone};
///
/// let mut tone = SweptTone::new(1.0 / 16.0, 0.5, 0.0);
/// let hit = Strike { bend: 3.0, hold_frames: 1 };
/// tone.trigger(hit);
/// assert_eq!(tone.next_frame(0.0), Some(1.0));           // phase 8/16
/// assert_eq!(tone.next_frame(0.0), Some(117.0 / 128.0)); // phase 9/16
/// assert_eq!(tone.next_frame(0.0), Some(11.0 / 32.0));   // phase 10/16, half level
///
/// tone.trigger(hit);
/// assert_eq!(tone.next_frame(0.0), Some(1.0));           // same first sample
/// ```
#[derive(Clone, Copy, Debug)]
pub struct SweptTone {
    oscillator: RoundedTriangle,
    level: f32,
    bend: f32,
    hold: u32,
    amp_decay: f32,
    pitch_decay: f32,
}

impl SweptTone {
    /// Configure the fundamental in cycles per sample and the two per-sample
    /// decay multipliers (zero is immediate, one sustains).
    #[must_use]
    pub fn new(cycles_per_sample: f32, amp_decay: f32, pitch_decay: f32) -> Self {
        Self {
            oscillator: RoundedTriangle::new(cycles_per_sample),
            level: 0.0,
            bend: 0.0,
            hold: 0,
            amp_decay: amp_decay.clamp(0.0, 1.0),
            pitch_decay: pitch_decay.clamp(0.0, 1.0),
        }
    }

    /// Start at full amplitude and `1 + bend` times the fundamental. The pitch
    /// falls immediately. The amplitude holds for the supplied frame count.
    pub fn trigger(&mut self, strike: Strike) {
        self.oscillator.reset();
        self.level = 1.0;
        self.bend = strike.bend.max(0.0);
        self.hold = strike.hold_frames;
    }

    /// Change the amplitude decay coefficient without restarting either envelope.
    pub fn set_amp_decay(&mut self, coefficient: f32) {
        self.amp_decay = coefficient.clamp(0.0, 1.0);
    }

    /// Change the fundamental in cycles per sample, preserving phase and both envelopes.
    pub fn set_frequency(&mut self, cycles_per_sample: f32) {
        self.oscillator.step = cycles_per_sample.max(0.0);
    }

    /// End the current strike immediately.
    pub fn stop(&mut self) {
        self.level = 0.0;
    }

    /// Whether the amplitude envelope is above the chosen cutoff (0..=1).
    #[must_use]
    pub fn is_active(&self, floor: f32) -> bool {
        self.level > floor
    }

    /// Advance the tone and return bipolar audio. Subtracting the supplied
    /// envelope floor brings the tail smoothly to zero. Below it the oscillator
    /// sleeps and returns `None`, so a composite can skip its other layers.
    #[inline]
    pub fn next_frame(&mut self, floor: f32) -> Option<f32> {
        if !self.is_active(floor) {
            return None;
        }

        let sample = self.oscillator.next_frame(1.0 + self.bend) * (self.level - floor);

        // Consume the hold after rendering. Pitch decays on every sounding
        // frame, including the frames spent at full amplitude.
        if self.hold == 0 {
            self.level *= self.amp_decay;
        } else {
            self.hold = self.hold.saturating_sub(1);
        }
        self.bend *= self.pitch_decay;
        Some(sample)
    }
}

impl<S: FromSample<f32>> Process<Strike, S> for SweptTone {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Strike, S>) {
        // One signed PCM16 count is the default tail cutoff for the graph node.
        let render = |tone: &mut Self, span: &mut [S]| {
            span.fill_with(|| S::from_sample(tone.next_frame(1.0 / 32768.0).unwrap_or(0.0)));
        };

        // Render up to each strike. The addressed frame starts the new tone,
        // so the start of a host block has no special meaning to its envelopes.
        let out = &mut cx.outputs[0];
        let mut start = 0;
        for event in cx.events {
            render(self, &mut out[start..event.frame]);
            self.trigger(event.message);
            start = event.frame;
        }
        render(self, &mut out[start..cx.frames]);
    }
}
