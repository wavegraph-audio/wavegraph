//! Hardware detents shared by the FM-1 and VIBEFM subtractive panels.
//! Keep the voice API in native units. Only front-panel edits snap to this grid.

use crate::{Adsr, Waveform};
use wavegraph_envelopes::adsr::TIMES_US;

/// Oscillator selector order, with eight-column labels for the FM-1 display.
pub const WAVEFORMS: [(Waveform, &str); 4] = [
    (Waveform::Sine, "SINE    "),
    (Waveform::Triangle, "TRIANGLE"),
    (Waveform::Sawtooth, "SAWTOOTH"),
    (Waveform::Square, "SQUARE  "),
];

/// Index of the fully open panel setting.
pub const MAX_CUTOFF_STEP: u8 = 66;

/// Filter frequency in Hz. Six equal steps per octave put step i at
/// 20,000 x 2^((i - 66) / 6) Hz. Round once to the nearest hertz so a
/// sweep on either host visits the same frequencies without runtime powf.
pub const CUTOFF_HZ: [u16; MAX_CUTOFF_STEP as usize + 1] = [
    10, 11, 12, 14, 16, 17, 20, 22, 25, 28, 31, 35, 39, 44, 49, 55, 62, 70, 78, 88, 98, 110, 124,
    139, 156, 175, 197, 221, 248, 278, 313, 351, 394, 442, 496, 557, 625, 702, 787, 884, 992, 1114,
    1250, 1403, 1575, 1768, 1984, 2227, 2500, 2806, 3150, 3536, 3969, 4454, 5000, 5612, 6300, 7071,
    7937, 8909, 10000, 11225, 12599, 14142, 15874, 17818, 20000,
];

/// Initial amp contour on the keyboard panels. A bare voice still starts
/// with the instantaneous gate, so existing DSP callers keep their timing.
pub const INITIAL_AMP: Adsr = Adsr {
    attack_us: 8_000,
    decay_us: 160_000,
    sustain_percent: 70,
    release_us: 125_000,
};

/// Each time fader travels in envelope detents, sustain in whole percent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    /// Rise from the current amplitude to the peak.
    Attack,
    /// Fall from peak to the held level.
    Decay,
    /// Held level, as a percentage of peak.
    Sustain,
    /// Return to zero after key release.
    Release,
}

impl Stage {
    /// Physical left-to-right fader order.
    pub const ALL: [Self; 4] = [Self::Attack, Self::Decay, Self::Sustain, Self::Release];

    // Retain the SH-style FM-1 attack range of 1.5 ms to 4 s.
    // Decay and release span 2 ms to 10 s. Both ranges exclude zero.
    fn times(self) -> &'static [u32] {
        match self {
            Self::Attack => &TIMES_US[1..=34],
            Self::Decay | Self::Release => &TIMES_US[2..],
            Self::Sustain => &[],
        }
    }

    /// Read the fader position and last detent. A time between detents
    /// reads as the next longer time but leaves the playing envelope alone.
    #[must_use]
    pub fn position(self, env: Adsr) -> (u8, u8) {
        let (index, last) = self.insertion(env);
        (index.min(last), last)
    }

    // Imported envelopes can exceed the panel range. Preserve the insertion
    // point just past the last detent so one step down reaches the maximum.
    fn insertion(self, env: Adsr) -> (u8, u8) {
        let us = match self {
            Self::Attack => env.attack_us,
            Self::Decay => env.decay_us,
            Self::Release => env.release_us,
            Self::Sustain => return (env.sustain_percent, 100),
        };
        let times = self.times();
        let last = times.len().saturating_sub(1);
        let index = times.partition_point(|&t| t < us);
        (detent(index), detent(last))
    }

    /// Set an absolute detent, clamping to the available travel.
    pub fn set(self, env: &mut Adsr, position: u8) {
        let dest = match self {
            Self::Attack => &mut env.attack_us,
            Self::Decay => &mut env.decay_us,
            Self::Release => &mut env.release_us,
            Self::Sustain => {
                env.sustain_percent = position.min(100);
                return;
            }
        };
        let times = self.times();
        *dest = times[usize::from(position).min(times.len().saturating_sub(1))];
    }

    /// Turn one control without snapping unrelated times to panel values.
    pub fn turn(self, env: &mut Adsr, delta: i8) {
        if delta == 0 {
            return;
        }
        let (index, _) = self.insertion(*env);
        self.set(env, index.saturating_add_signed(delta));
    }
}

// Both the detent indices and the insertion point past the end fit in u8.
fn detent(index: usize) -> u8 {
    const {
        assert!(TIMES_US.len() <= u8::MAX as usize);
    }
    u8::try_from(index).expect("bounded envelope table")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_and_fader_visit_the_same_detents() {
        for stage in Stage::ALL {
            let mut fader = INITIAL_AMP;
            let last = stage.position(fader).1;
            stage.set(&mut fader, 0);
            let mut encoder = fader;
            for i in 1..=last {
                stage.set(&mut fader, i);
                stage.turn(&mut encoder, 1);
                assert_eq!(encoder, fader);
                assert_eq!(stage.position(fader), (i, last));
            }
            stage.turn(&mut encoder, 1);
            assert_eq!(encoder, fader);
        }
    }

    #[test]
    fn long_imported_attack_only_snaps_when_edited() {
        let mut env = Adsr {
            attack_us: 6_000_000,
            ..INITIAL_AMP
        };
        let (pos, max) = Stage::Attack.position(env);
        assert_eq!(pos, max);
        Stage::Release.turn(&mut env, 1);
        Stage::Attack.turn(&mut env, 0);
        assert_eq!(env.attack_us, 6_000_000);
        Stage::Attack.turn(&mut env, -1);
        assert_eq!(env.attack_us, 4_000_000);
    }
}
