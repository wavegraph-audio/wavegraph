//! Four-encoder banks for the performance panel and the envelope editor.
//! Both the displayed value and the control that changes it borrow the
//! same patch parameter, paired with its last valid detent.

use crate::Patch;

impl Patch {
    /// Cutoff, pitch sweep, pulse width, and stereo chorus speed.
    pub fn performance_knobs(&mut self) -> [(&mut u8, u8); 4] {
        [
            (&mut self.cutoff, 127),
            (&mut self.sweep, 127),
            (&mut self.pwm, 127),
            (&mut self.chorus, 127),
        ]
    }

    /// Width and destination of each ramp on a panel envelope plot.
    ///
    /// Draw time in knob units so short attacks stay visible beside long
    /// decays. Each ramp gets three additional units so its endpoints
    /// remain distinct even at zero. The player determines the actual
    /// sustain time. Show a fixed 24-unit hold between T3 and T4.
    #[must_use]
    pub fn display_segments(self) -> [(usize, u8); 5] {
        let [a, b, c, release] = self.times.map(|t| usize::from(t).saturating_add(3));
        let [l1, l2, l3] = self.levels;
        [(a, l1), (b, l2), (c, l3), (24, l3), (release, 0)]
    }
}

/// The editor follows the FM-1's page order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopePage {
    /// Four segment durations.
    Times,
    /// Three destinations and filter resonance.
    Levels,
    /// Oscillator wave selectors and sub level.
    Dco,
    /// High-pass filter, filter modulation, PWM rate, and noise level.
    Tone,
}

impl EnvelopePage {
    /// Cycle through the four editor pages, wrapping in either direction.
    #[must_use]
    pub fn turn(self, delta: i16) -> Self {
        match (self as i16).saturating_add(delta).rem_euclid(4) {
            0 => Self::Times,
            1 => Self::Levels,
            2 => Self::Dco,
            _ => Self::Tone,
        }
    }

    /// Editable fields and their inclusive maxima in physical knob order.
    pub fn knobs(self, patch: &mut Patch) -> [(&mut u8, u8); 4] {
        match self {
            Self::Times => patch.times.each_mut().map(|time| (time, 127)),
            Self::Levels => {
                let [a, b, c] = &mut patch.levels;
                [(a, 127), (b, 127), (c, 127), (&mut patch.resonance, 127)]
            }
            Self::Dco => [
                (&mut patch.pulse_wave, 3),
                (&mut patch.saw_wave, 5),
                (&mut patch.sub_wave, 5),
                (&mut patch.sub_level, 3),
            ],
            Self::Tone => [
                (&mut patch.hpf, 3),
                (&mut patch.filter_env, 127),
                (&mut patch.pwm_rate, 127),
                (&mut patch.noise, 3),
            ],
        }
    }
}
