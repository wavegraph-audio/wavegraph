//! Follow a note from its envelope to the input of the stereo chorus.
//!
//! The patch prepares a [`Tone`] once. A free-running [`Modulation`] clock
//! supplies the same pulse widths and noise to every key at a given frame.
//! Each [`Voice`] owns the state that must differ between keys, including
//! its position on the envelope, oscillator phase, and filter history.
//! See [`super::Patch`] for the original controls and [`super::Hoover`]
//! for the signal path.

use super::Patch;
use wavegraph_core::midi::Note;
use wavegraph_envelopes::linear::{Envelope, Timing};
use wavegraph_voices::{FourPoleLowPass, Pwm, VoiceMode, VoiceState};

#[derive(Debug)]
pub(super) struct Tone {
    pwm_depth: f32,
    pwm_moving: bool,
    noise_level: f32,
    pulse_wave: u8,
    saw_wave: u8,
    saw_mask: u32,
    sub_mask: u32,
    sub_gain: f32,
    sub_bias: f32,
    hpf_mix: f32,
    hpf_pole: f32,
    feedback: f32,
    cutoff: f32,
    env_depth: f32,
    g_max: f32,
    period: f32,
    sweep: f32,
    pitch_reference: f32,
}

impl Tone {
    pub(super) fn new(p: Patch, period: f32) -> Self {
        // The panel sends integers. Normalize cutoff to 0..1 before
        // bending its response, and resonance to a feedback gain of 0..2.
        // The sub has four level settings from silent to a step of 0.5.
        let cutoff = f32::from(p.cutoff.min(127)) / 127.0;
        let feedback = f32::from(p.resonance.min(127)) * (2.0 / 127.0);
        let sub_gain = f32::from(p.sub_level.min(3)) / 6.0;

        // The sub is high when *all* selected phase bits are set. One
        // required bit passes half a cycle, two pass a quarter. Changing
        // the second bit redistributes those high intervals. Their total
        // duration gives the mean to subtract from the unipolar pulse.
        let (sub_mask, mean) = match p.sub_wave {
            1 | 5 => (0xc000_0000, 0.25),
            2 => (0xa000_0000, 0.25),
            3 => (0x9000_0000, 0.25),
            _ => (0x8000_0000, 0.5),
        };

        // The reference is the envelope level at which the key is in
        // tune. Clamp it away from zero because it divides the sweep below.
        let pitch_reference = f32::from(p.pitch_reference.clamp(64, 127)) / 127.0;

        Self {
            // Leave 6% of the saw gate open at maximum travel. The pulse
            // uses half that width, giving it a minimum duty cycle of 3%.
            pwm_moving: p.pwm_rate != 0,
            pwm_depth: 0.94 * f32::from(p.pwm.min(127)) / 127.0,
            noise_level: f32::from(p.noise.min(3)),
            pulse_wave: p.pulse_wave,
            saw_wave: p.saw_wave,

            // Phase bits 30 and 28 cycle twice and eight times per
            // fundamental cycle. Saw 5 requires both gates to be open.
            // Saw 3 gets a moving threshold instead, in Tone::saw.
            saw_mask: match p.saw_wave {
                2 => 1 << 30,
                4 => 1 << 28,
                5 => (1 << 30) | (1 << 28),
                _ => 0,
            },

            // The stored phase runs two octaves down. Shifting the mask
            // right tests bits that cycle twice as fast, putting sub
            // shapes 0..3 one octave below the key and 4..5 two below.
            sub_mask: if p.sub_wave < 4 {
                sub_mask >> 1
            } else {
                sub_mask
            },
            sub_gain,
            sub_bias: mean * sub_gain,

            // Add half the low band for bass boost, leave it alone for
            // flat, or subtract it for high-pass. The last two settings
            // differ in how fast the low-band estimate follows the input.
            hpf_mix: match p.hpf {
                0 => 0.5,
                1 => 0.0,
                _ => -1.0,
            },
            hpf_pole: ((if p.hpf >= 3 { 3500.0 } else { 850.0 }) * period).min(1.0),

            // Square the knob position for finer control at the dark
            // end. These rates, the envelope range, and the ceiling on
            // g are WaveGraph choices. Higher feedback leaves less room
            // to open the filter before the loop starts ringing strongly.
            feedback,
            cutoff: 700.0 + 90_000.0 * cutoff * cutoff,
            env_depth: 1.18 * (f32::from(p.filter_env.min(127)) / 127.0),
            g_max: 0.94 - 0.15 * feedback,
            period,

            // A full sweep starts at 1/4 frequency and reaches unity
            // at the reference. That rise of 3/4 over pitch_reference
            // sets the slope in frequency ratio per unit of envelope.
            sweep: (0.75 * f32::from(p.sweep.min(127)) / 127.0) / pitch_reference,
            pitch_reference,
        }
    }

    fn filter_coefficient(&self, level: f32) -> f32 {
        // At envelope level zero keep 30% of the base rate. Multiply
        // the modulated rate (per second) by the sample period to get
        // the fraction of the remaining error each pole closes per tick.
        // This control curve does not specify a measured cutoff in Hz.
        (self.cutoff * (0.30 + self.env_depth * level) * self.period).clamp(0.001, self.g_max)
    }

    #[inline]
    fn saw(&self, phase: Phase, frame: &Frame) -> f32 {
        // Double the main phase for saw 3's gate. Each half-cycle has
        // its own opening edge, but the ramp rises only once per cycle.
        let open = if self.saw_wave == 3 {
            f32::from((phase.main.wrapping_shl(1) >> 16) as u16) >= frame.saw_at
        } else {
            (1..=5).contains(&self.saw_wave) && phase.main & self.saw_mask == self.saw_mask
        };
        if open {
            (0.43 / 65536.0) * phase.ramp
        } else {
            0.0
        }
    }

    #[inline]
    fn sub(&self, phase: Phase) -> f32 {
        // The mask selects the octave and the high parts of each cycle
        // directly from the slow counter, before its high bits are lost.
        if phase.sub & self.sub_mask == self.sub_mask {
            self.sub_gain
        } else {
            0.0
        }
    }
}

/// Three readings of one DCO counter at the same instant. The pulse,
/// saw, and sub branches share this value, even during a pitch sweep.
#[derive(Clone, Copy)]
struct Phase {
    sub: u32,
    main: u32,
    ramp: f32,
}

impl Phase {
    #[inline]
    fn advance(counter: &mut u32, step: u32) -> Self {
        // Wrap the sub phase modulo 2^32. Discarding its top two bits
        // multiplies the number of turns by four. The high word of the
        // resulting main phase gives a ramp from 0 through 65535.
        *counter = counter.wrapping_add(step);
        let main = counter.wrapping_shl(2);
        Self {
            sub: *counter,
            main,
            ramp: f32::from((main >> 16) as u16),
        }
    }

    #[inline]
    fn pulse(self, frame: &Frame) -> f32 {
        // A pulse has constant height. PWM moves only its leading edge.
        if self.ramp >= frame.pulse_at {
            0.30
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    pulse_at: f32,
    saw_at: f32,
    bias: f32,
}
impl Frame {
    pub(super) const ZERO: Self = Self {
        pulse_at: 0.0,
        saw_at: 0.0,
        bias: 0.0,
    };

    #[inline]
    fn mix(&self, pulse: f32, saw: f32, sub: f32) -> f32 {
        // The bias contains this frame's noise and DC correction. Keep
        // the original addition order before the resonant filter.
        self.bias + pulse + saw + sub
    }
}

#[derive(Debug)]
pub(super) struct Modulation {
    pwm: Pwm,
    noise: u32,
}

impl Modulation {
    pub(super) fn new(rate: u8, period: f32) -> Self {
        let mut modulation = Self {
            pwm: Pwm::STOPPED,
            noise: 1,
        };
        modulation.set_rate(rate, period);
        modulation
    }

    pub(super) fn set_rate(&mut self, rate: u8, period: f32) {
        // Hoover's quadratic panel curve gives fine control at low speeds
        // and reaches about 5.75 Hz at 127. Position zero fixes the width
        // while the underlying triangle continues its 50-second cycle.
        let rate = f32::from(rate.min(127));
        self.pwm.set_rate(0.02 + 0.000355 * rate * rate, period);
    }

    // A linear congruential generator (LCG) gives repeatable noise.
    // Use the Numerical Recipes pair for a 32-bit word. Wrapping
    // arithmetic supplies the modulus 2^32. See the table of LCGs in
    // https://www.cs.unm.edu/~jhaugh/slides/cs241/lecture24-LCGCipher.html
    const LCG_MUL: u32 = 1_664_525;
    const LCG_ADD: u32 = 1_013_904_223;

    pub(super) fn frame(&mut self, tone: &Tone) -> Frame {
        // All four voices see the same moving pulse and saw gates.
        let folded = self.pwm.tick();
        let motion = if tone.pwm_moving {
            f32::from(folded) / 32768.0
        } else {
            1.0
        };

        // width is the fraction w of each half-cycle that the chopped
        // saw passes. The rectangular pulse has one window of length
        // w/2 per whole cycle. At zero depth, pulse 3 is square. Full
        // depth can narrow it to 3% duty even with the rate set to zero.
        let width = 1.0 - tone.pwm_depth * motion;
        let duty = match tone.pulse_wave {
            1 => 0.5,
            2 => 0.25,
            3 => width * 0.5,
            _ => 0.0,
        };

        // Find the area under the gated unit ramp x(p) = p, 0 <= p < 1.
        // Saw 3 keeps the last w/2 of each half. The mean ramp heights
        // there are 1/2 - w/4 and 1 - w/4. Multiplying their sum by
        // w/2 gives w*(3 - w)/4. With w = 1 we recover the plain saw.
        //
        // For a fixed gate, requiring a phase bit of weight b raises
        // the mean height while open by b/2 and halves the open time.
        // Saw 2 uses b = 1/4, saw 4 uses 1/16, and saw 5 requires both.
        // Its area is (1/2 + 1/8 + 1/32)/4 = 21/128 = 0.1640625.
        let saw_dc = match tone.saw_wave {
            1 => 0.5,
            2 => 0.3125,
            3 => width * (3.0 - width) * 0.25,
            4 => 0.265625,
            5 => 0.1640625,
            _ => 0.0,
        };

        // Advance once for the whole instrument. Use the high 16 bits
        // as a fraction in [0, 1), then center a noise band 0.018 wide.
        self.noise = self
            .noise
            .wrapping_mul(Self::LCG_MUL)
            .wrapping_add(Self::LCG_ADD);
        let noise = f32::from((self.noise >> 16) as u16) * (0.018 / 65536.0) - 0.009;

        // A gate open for fraction d of a cycle starts at phase 1 - d.
        // Convert to the same 16-bit units as the ramp. Subtract the
        // ideal waveform means at this width before the resonant filter.
        // Discrete sampling and changing width can leave a small residual.
        Frame {
            pulse_at: 65536.0 * (1.0 - duty),
            saw_at: 65536.0 * (1.0 - width),
            bias: noise * tone.noise_level - 0.30 * duty - 0.43 * saw_dc - tone.sub_bias,
        }
    }

    /// Skip an inaudible span without resetting the PWM or noise on the next key.
    pub(super) fn advance(&mut self, mut n: usize) {
        self.pwm.advance(n);

        // One noise tick is F(x) = m*x + a. Two ticks give
        // F(F(x)) = m^2*x + (m + 1)*a. Square the transform on each
        // pass to get jumps of 1, 2, 4, ... frames. Applying just the
        // jumps selected by the bits of n gives exactly F^n in O(log n).
        let (mut mul, mut add) = (Self::LCG_MUL, Self::LCG_ADD);
        while n != 0 {
            if n & 1 != 0 {
                self.noise = self.noise.wrapping_mul(mul).wrapping_add(add);
            }

            // The new increment still needs the old multiplier.
            add = add.wrapping_mul(mul.wrapping_add(1));
            mul = mul.wrapping_mul(mul);
            n >>= 1;
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Voice {
    pub(super) note: Note,
    pub(super) env: Envelope<3>,
    phase: u32,
    base_step: f32,
    filter: FourPoleLowPass,
    low: f32,
    gain: f32,
}
impl Voice {
    pub(super) fn state(&self) -> VoiceState {
        if self.env.is_idle() {
            VoiceState::Idle
        } else if self.env.is_gated() {
            VoiceState::Held(self.note.number)
        } else {
            VoiceState::Released(self.note.number)
        }
    }

    pub(super) const EMPTY: Self = Self {
        note: Note {
            number: 0,
            velocity: 0,
        },
        env: Envelope::IDLE,
        phase: 0,
        base_step: 0.0,
        filter: FourPoleLowPass::ZERO,
        low: 0.0,
        gain: 0.0,
    };

    /// The shared accumulator runs at f/4 for the deep sub. Changing
    /// spread keeps its phase, filter history, and pitch contour intact.
    #[allow(clippy::cast_precision_loss)]
    pub(super) fn retune(&mut self, step: u32) {
        self.base_step = step as f32 * 0.25;
    }

    pub(super) fn strike(note: Note, step: u32, t: &Timing<3>, mode: VoiceMode) -> Self {
        // Allow one quarter of the nominal level per key at full
        // velocity. Unison starts all four phases together, so halve
        // that gain again (about -6 dB) for the correlated attack.
        let gain = f32::from(note.velocity) / (127.0 * 4.0);

        let mut voice = Self {
            note,
            gain: if mode.is_unison() { gain * 0.5 } else { gain },
            ..Self::EMPTY
        };
        voice.retune(step);

        // Reset this key's filter and phase above, then start T1. Other
        // keys keep their contours. The global PWM and chorus run on.
        voice.env.strike(t);
        voice
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the quarter-rate increment is finite and fits u32 even at maximum pitch overshoot"
    )]
    fn increment(base_step: f32, level: f32, tone: &Tone) -> u32 {
        // With reference r and slope s, the line of pitch ratios
        // through (r, 1) is 1 + s*(level - r). Apply it to the phase
        // step before truncation. Levels above r keep climbing past
        // the played pitch. At zero sweep the step stays constant.
        (base_step * (1.0 - tone.sweep * (tone.pitch_reference - level))) as u32
    }

    pub(super) fn mix(&mut self, frames: &[Frame], dry: &mut [f32], tone: &Tone, t: &Timing<3>) {
        if self.env.is_idle() {
            return;
        }

        // Bind each stateful kernel to its own part of the key. The WGL
        // schedule chooses the data dependencies and calls each once.
        let pitch = |level| Self::increment(self.base_step, level, tone);
        let mut phase = |step| Phase::advance(&mut self.phase, step);

        // Track the low band with one pole. At DC, low tends to x, so
        // adding hpf_mix*low gives gains 1.5, 1, or 0. Faster changes
        // pass through before the low-band estimate catches up.
        let mut high_pass = |x: f32| {
            self.low += tone.hpf_pole * (x - self.low);
            x + tone.hpf_mix * self.low
        };

        // Close the resonance loop around all four poles. The fourth
        // stage still holds the previous frame, so the feedback path
        // includes one sample of delay and needs no simultaneous solve.
        let mut low_pass = |x: f32, g| {
            let input = x - tone.feedback * self.filter.output();
            self.filter.process(input, g)
        };
        let amplify = |x: f32, level: f32| x * level * self.gain;

        // After T3 the held level fixes both pitch and cutoff. Hoist
        // their calculations out of the loop. Phase, pulse widths,
        // noise, and filter memories still change on every frame.
        if let Some(level) = self.env.held_level() {
            let envelope = || level;
            include!(concat!(env!("OUT_DIR"), "/held.rs"));
        } else {
            // During any ramp, including release, advance the envelope
            // exactly once. The same value sets the oscillator step,
            // opens the filter, and scales the filtered sample.
            let mut envelope = || self.env.advance(t);
            include!(concat!(env!("OUT_DIR"), "/ramp.rs"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dominator_overshoots_and_settles_at_the_played_pitch() {
        let patch = Patch::DOMINATOR;
        let increment = |level, tone: &Tone| Voice::increment(1_000_000.0, level, tone);
        let tone = Tone::new(patch, 1.0 / 44_118.0);
        let hold = f32::from(patch.levels[2]) / 127.0;
        assert!(increment(0.0, &tone).abs_diff(250_000) <= 1);
        assert!((1_330_000..1_350_000).contains(&increment(1.0, &tone)));
        assert_eq!(increment(hold, &tone), 1_000_000);

        let dry_pitch = Tone::new(Patch { sweep: 0, ..patch }, 1.0 / 44_118.0);
        for level in [0.0, hold, 1.0] {
            assert_eq!(increment(level, &dry_pitch), 1_000_000);
        }
    }
}
