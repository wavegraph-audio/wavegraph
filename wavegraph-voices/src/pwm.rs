//! Pulse-width modulation (PWM) moves an oscillator's switching edge.
//! A slow triangle sweeps from the resting edge to the deepest setting
//! and back. The oscillator sets the two limits and balances its waveform
//! for the changing duty cycle.

use wavegraph_lfo::{Phase, PhaseControl};

/// Free-running triangle clock for pulse-width modulation.
///
/// Call [`Self::tick`] once per audio frame. An instrument can give
/// several oscillators the same motion, or keep a clock per voice.
/// During a rest, [`Self::advance`] reaches the same phase in one step.
/// Setting a new rate changes only the slope, leaving the phase intact.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Pwm(Phase);

impl Pwm {
    /// Stationary at the start of a sweep.
    pub const STOPPED: Self = Self(Phase::ZERO);

    /// Set the frequency in Hz for a sample period in seconds.
    /// Use frequencies below Nyquist. A zero rate freezes the clock.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Whole phase counts round down. Negative or NaN products saturate to zero."
    )]
    pub fn set_rate(&mut self, hz: f32, period: f32) {
        // The product is cycles per sample. One turn fills the entire
        // u32 range, so wrapping addition implements reduction modulo one.
        self.0.control(PhaseControl {
            increment: (hz * period * 4_294_967_296.0) as u32,
            phase: None,
        });
    }

    /// Whether the phase advances at this sample rate.
    #[must_use]
    pub const fn is_moving(self) -> bool {
        self.0.increment() != 0
    }

    /// Return the current excursion in Q15 (0..=32767), then advance one frame.
    #[inline]
    #[must_use]
    pub fn tick(&mut self) -> u16 {
        let motion = self.0.unipolar_triangle_q15();
        self.0.advance(1);
        motion
    }

    /// Skip an unobserved span, including silent voices in a polyphonic bank.
    pub fn advance(&mut self, frames: usize) {
        self.0.advance(frames);
    }
}

// Tenths of a hertz. Use fine steps for slow sweeps, then roughly three
// steps per octave up to 20 Hz, with closer spacing at the fast end.
const RATES: [u16; PwmRate::MAX_INDEX as usize + 1] = [
    0, 1, 2, 3, 4, 5, 6, 8, 10, 13, 16, 20, 25, 32, 40, 50, 63, 80, 100, 125, 160, 200, 220, 250,
    280, 320,
];

/// Square-wave sweep rate for [`SubtractiveVoice`](crate::SubtractiveVoice).
/// The default leaves the pulse at its static shape setting.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PwmRate(u8);

impl PwmRate {
    /// Use a fixed duty cycle.
    pub const OFF: Self = Self(0);

    /// Last detent, 32 Hz.
    pub const MAX_INDEX: u8 = 25;

    /// Select the nearest rate in tenths of a hertz. Ties favor the slower rate.
    #[must_use]
    pub fn from_tenths_hz(rate: u16) -> Self {
        (0..=Self::MAX_INDEX)
            .map(Self)
            .min_by_key(|setting| setting.tenths_hz().abs_diff(rate))
            .unwrap_or(Self::OFF)
    }

    /// Position on the rate control. Zero is off.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }

    /// Sweep frequency in tenths of a hertz.
    #[must_use]
    pub const fn tenths_hz(self) -> u16 {
        RATES[self.0 as usize]
    }

    /// Turn the rate control, stopping at either end.
    #[must_use]
    pub fn turn(self, delta: i8) -> Self {
        Self(self.0.saturating_add_signed(delta).min(Self::MAX_INDEX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detents_round_trip_and_clamp_at_both_ends() {
        let mut rate = PwmRate::OFF;
        for expected in RATES {
            assert_eq!(rate.tenths_hz(), expected);
            assert_eq!(PwmRate::from_tenths_hz(expected), rate);
            rate = rate.turn(1);
        }
        assert_eq!(rate, PwmRate::from_tenths_hz(u16::MAX));
        assert_eq!(rate.turn(i8::MIN), PwmRate::OFF);
        assert_eq!(PwmRate::from_tenths_hz(9).tenths_hz(), 8);
    }

    #[test]
    fn triangle_runs_both_directions_and_retuning_preserves_phase() {
        let mut clock = Pwm::STOPPED;
        clock.set_rate(1.0, 1.0 / 8.0);
        let cycle = core::array::from_fn(|_| clock.tick());
        assert_eq!(cycle, [0, 8192, 16384, 24576, 32767, 24575, 16383, 8191]);
        clock.advance(2);
        clock.set_rate(0.0, 1.0 / 8.0);
        clock.advance(usize::MAX);
        assert_eq!(clock.tick(), 16384);
        clock.set_rate(2.0, 1.0 / 8.0);
        assert_eq!(clock.tick(), 16384);
        assert_eq!(clock.tick(), 32767);
    }

    #[test]
    fn skipping_a_rest_matches_stepping_across_wraparound() {
        let mut clock = Pwm::STOPPED;
        clock.set_rate(5.75, 544.0 / 24_000_000.0);
        let mut silent = clock;
        for frames in [0, 1, 127, 128, 129, 30_001] {
            silent.advance(frames);
            for _ in 0..frames {
                let _ = clock.tick();
            }
            assert_eq!(clock, silent);
        }
    }
}
