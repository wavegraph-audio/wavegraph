//! Attack, decay, sustain, and release with live segment edits.

use crate::Cursor;

mod shape;
pub use shape::{Shape, Time};

/// Envelope times in microseconds, spaced approximately three steps per octave.
pub const TIMES_US: [u32; 39] = [
    0, 1_500, 2_000, 3_000, 4_000, 5_000, 6_000, 8_000, 10_000, 12_000, 16_000, 20_000, 25_000,
    32_000, 40_000, 50_000, 64_000, 80_000, 100_000, 125_000, 160_000, 200_000, 250_000, 320_000,
    400_000, 500_000, 640_000, 800_000, 1_000_000, 1_250_000, 1_600_000, 2_000_000, 2_500_000,
    3_200_000, 4_000_000, 5_000_000, 6_400_000, 8_000_000, 10_000_000,
];

/// Attack, decay, sustain and release settings, independent of sample rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Adsr {
    /// Time from note-on to peak gain.
    pub attack_us: u32,
    /// Time from peak gain to the sustain level.
    pub decay_us: u32,
    /// Held level as a percentage of peak gain, clamped to 100.
    pub sustain_percent: u8,
    /// Time from note-off to silence, starting at the current gain.
    pub release_us: u32,
}

impl Adsr {
    /// Immediate attack and release at full sustain.
    pub const GATE: Self = Self {
        attack_us: 0,
        decay_us: 0,
        sustain_percent: 100,
        release_us: 0,
    };

    /// Prepare the segment lengths for a clock in seconds per sample.
    /// Durations round to the nearest frame. A nonpositive or nonfinite
    /// period gives instantaneous segments.
    #[must_use]
    // Multiple instrument editors share this control-rate conversion in flash.
    #[cfg_attr(target_os = "none", inline(never))]
    #[allow(clippy::cast_lossless, reason = "From is not const on the MSRV.")]
    pub const fn at_sample_period(self, sample_period: f32) -> Timing {
        let frames_per_us = if sample_period > 0.0 && sample_period.is_finite() {
            0.000_001 / sample_period
        } else {
            0.0
        };
        let sustain = if self.sustain_percent > 100 {
            100
        } else {
            self.sustain_percent
        };
        Timing {
            attack: Ramp::from_us(self.attack_us, frames_per_us),
            decay: Ramp::from_us(self.decay_us, frames_per_us),
            sustain: sustain as f32 / 100.0,
            release: Ramp::from_us(self.release_us, frames_per_us),
            sustain_slew: Ramp::from_us(4_000, frames_per_us),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Ramp {
    frames: u32,
    inv_frames: f32,
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Envelope interpolation uses f32."
)]
impl Ramp {
    const fn new(frames: u32) -> Self {
        Self {
            frames,
            inv_frames: if frames == 0 {
                0.0
            } else {
                1.0 / frames as f32
            },
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Positive frame counts round to the nearest frame and saturate at u32::MAX."
    )]
    const fn from_us(us: u32, frames_per_us: f32) -> Self {
        Self::new((us as f32 * frames_per_us + 0.5) as u32)
    }
}

/// Sample-rate-specific ADSR settings. All voices of a polyphonic instrument
/// can use the same timing, including its precomputed ramp reciprocals.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    attack: Ramp,
    decay: Ramp,
    sustain: f32,
    release: Ramp,
    sustain_slew: Ramp,
}

type AdsrCursor = Cursor<2>;
const ATTACK: usize = 0;
const DECAY: usize = 1;

/// The gain and gate state of one voice. Advance once per audio frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Envelope {
    cursor: AdsrCursor,
    from: f32,
    inv_frames: f32,
}

impl Envelope {
    /// A closed gate at zero gain, also suitable for a freshly stolen voice.
    pub const IDLE: Self = Self {
        cursor: AdsrCursor::IDLE,
        from: 0.0,
        inv_frames: 0.0,
    };

    /// Current envelope level in 0..=1, without advancing the clock.
    #[must_use]
    pub const fn level(&self) -> f32 {
        self.cursor.level
    }

    /// Whether the key is still held, including at zero sustain.
    #[must_use]
    pub fn is_gated(&self) -> bool {
        self.cursor.gated()
    }

    /// Whether a released voice has reached silence and can be reclaimed.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        !self.is_gated() && self.level() == 0.0
    }

    /// Begin attack from the current level. A gate already held plays legato.
    pub fn gate_on(&mut self, timing: &Timing) {
        if !self.is_gated() {
            self.cursor.stage = ATTACK;
            self.begin(timing.attack);
        }
    }

    /// Release from the current level. Repeated note-offs do not extend the tail.
    pub fn gate_off(&mut self, timing: &Timing) {
        if self.is_gated() {
            self.cursor.stage = AdsrCursor::RELEASE;
            self.begin(timing.release);
            if self.cursor.left == 0 {
                self.cursor.level = 0.0;
            }
        }
    }

    /// Apply an edit before advancing with the new timing. Preserve the
    /// current gain and the fraction of the active segment still to run.
    /// A sustain edit on a held plateau slews over four milliseconds.
    // Keep one copy of the live-edit path across voices and instruments.
    #[cfg_attr(target_os = "none", inline(never))]
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The remaining duration rounds to the nearest nonnegative frame count."
    )]
    pub fn retime(&mut self, old: &Timing, new: &Timing) {
        let (before, after) = match self.cursor.stage {
            ATTACK if old.attack.frames != new.attack.frames => (old.attack, new.attack),
            AdsrCursor::RELEASE if old.release.frames != new.release.frames => {
                (old.release, new.release)
            }
            DECAY if old.decay.frames != new.decay.frames || old.sustain != new.sustain => {
                (old.decay, new.decay)
            }
            AdsrCursor::HOLD if old.sustain != new.sustain => {
                self.begin(new.sustain_slew);
                return;
            }
            _ => return,
        };
        let left = (self.cursor.left as f32 * (after.frames as f32 / before.frames.max(1) as f32)
            + 0.5) as u32;
        self.begin(Ramp::new(left));
    }

    fn begin(&mut self, ramp: Ramp) {
        self.from = self.cursor.level;
        self.cursor.left = ramp.frames;
        self.inv_frames = ramp.inv_frames;
    }

    /// Advance by `frames` samples if all of them can reuse the current
    /// level. On failure leave the envelope untouched for scalar playback.
    ///
    /// This covers sustain and a decay or sustain edit whose start and
    /// target coincide. Retain the remaining time even on a flat decay.
    /// A later edit can lower the target before the decay has finished.
    #[must_use]
    pub fn advance_if_constant(&mut self, timing: &Timing, frames: u32) -> bool {
        // In decay and hold, level = sustain + (from - sustain) * weight.
        // A zero multiplier proves the entire ramp is flat. Two equal
        // rounded samples alone would not rule out later movement.
        let cursor = &mut self.cursor;
        if !matches!(cursor.stage, DECAY | AdsrCursor::HOLD)
            || cursor.level != timing.sustain
            || (cursor.left != 0 && self.from != timing.sustain)
        {
            return false;
        }

        // At decay's endpoint the scalar clock enters hold with no
        // remaining samples. Any excess frames stay at that same level.
        cursor.left = cursor.left.saturating_sub(frames);
        if frames != 0 && cursor.stage == DECAY && cursor.left == 0 {
            cursor.next_stage();
        }
        true
    }

    /// Skip `frames` samples whose intermediate levels are inaudible.
    /// The next gate or edit sees the same state as after scalar playback.
    pub fn advance_by(&mut self, timing: &Timing, mut frames: u32) {
        // Each ramp is evaluated from its starting level and time left.
        // Only attack changes the target of the following ramp. Visit its
        // peak, then let the first sample after the peak initialize decay.
        // Decay and hold share a target, so the last step can span both.
        while frames != 0 {
            let span = if self.cursor.stage == ATTACK {
                frames.min(self.cursor.left.max(1))
            } else {
                frames
            };
            // Leave the final tick to advance so rounding and the exact
            // endpoint agree with the ordinary sample loop.
            self.cursor.left = self.cursor.left.saturating_sub(span.saturating_sub(1));
            self.advance(timing);
            frames = frames.saturating_sub(span);
        }
    }

    /// Advance one sample and return its gain in 0..=1.
    #[allow(
        clippy::cast_precision_loss,
        reason = "Envelope interpolation uses f32."
    )]
    pub fn advance(&mut self, timing: &Timing) -> f32 {
        if self.cursor.stage == ATTACK && self.cursor.left == 0 {
            self.cursor.level = 1.0;
            self.cursor.next_stage();
            self.begin(timing.decay);
        }
        let attack = self.cursor.stage == ATTACK;
        let target = match self.cursor.stage {
            ATTACK => 1.0,
            AdsrCursor::RELEASE => 0.0,
            _ => timing.sustain,
        };
        self.cursor.advance(target, |_, left| {
            let left = left as f32 * self.inv_frames;
            let weight = if attack { left } else { left * left };
            target + (self.from - target) * weight
        });
        if self.cursor.stage == DECAY && self.cursor.left == 0 {
            self.cursor.next_stage();
        }
        self.level()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipping_matches_scalar_playback_across_ramps_and_live_edits() {
        // At 1 kHz every integer millisecond is a segment boundary we
        // can hit exactly, including the four-frame sustain slew.
        for attack_us in [0, 3_000] {
            for decay_us in [0, 5_000] {
                let patch = Adsr {
                    attack_us,
                    decay_us,
                    sustain_percent: 40,
                    release_us: 7_000,
                };
                let timing = patch.at_sample_period(0.001);
                let edited = Adsr {
                    sustain_percent: 75,
                    ..patch
                }
                .at_sample_period(0.001);

                let compare = |start: Envelope, timing: &Timing| {
                    let mut scalar = start;
                    for count in 0..=16 {
                        let mut skipped = start;
                        skipped.advance_by(timing, count);
                        assert_eq!(skipped, scalar);
                        scalar.advance(timing);
                    }
                };
                let mut env = Envelope::IDLE;
                env.gate_on(&timing);
                for _ in 0..12 {
                    compare(env, &timing);
                    let mut released = env;
                    released.gate_off(&timing);
                    compare(released, &timing);
                    env.advance(&timing);
                }
                env.retime(&timing, &edited);
                assert!(!env.advance_if_constant(&edited, 4));
                compare(env, &edited);
            }
        }
    }

    #[test]
    fn flat_decay_preserves_remaining_time_and_subsequent_live_edits() {
        // One millisecond per frame makes the segment boundaries exact.
        let patch = Adsr {
            attack_us: 2_000,
            decay_us: 40_000,
            sustain_percent: 100,
            release_us: 7_000,
        };
        let timing = patch.at_sample_period(0.001);
        let edited = Adsr {
            decay_us: 80_000,
            sustain_percent: 20,
            ..patch
        }
        .at_sample_period(0.001);
        let mut start = Envelope::IDLE;
        start.gate_on(&timing);
        for _ in 0..3 {
            start.advance(&timing);
        }

        // 39 frames remain of the flat decay. Before the boundary
        // a sustain edit retimes the decay. After it, the edit slews.
        for frames in [0, 1, 31, 38, 39, 40, 128] {
            let mut scalar = start;
            let mut fast = start;
            assert!(fast.advance_if_constant(&timing, frames));
            for _ in 0..frames {
                assert_eq!(scalar.advance(&timing), start.level());
            }
            assert_eq!(fast, scalar);
            for env in [&mut scalar, &mut fast] {
                env.retime(&timing, &edited);
            }
            for _ in 0..90 {
                assert_eq!(fast.advance(&edited), scalar.advance(&edited));
            }
        }
    }

    #[test]
    fn a_changing_envelope_cannot_be_skipped_even_when_samples_round_equal() {
        let timing = Adsr {
            attack_us: 1_000,
            decay_us: 10_000_000,
            sustain_percent: 99,
            release_us: 10_000,
        }
        .at_sample_period(1.0 / 48_000.0);
        let mut env = Envelope::IDLE;
        env.gate_on(&timing);
        let moving = |env: &mut Envelope| {
            let before = *env;
            assert!(!env.advance_if_constant(&timing, 31));
            assert_eq!(*env, before);
        };
        moving(&mut env);
        for _ in 0..49 {
            env.advance(&timing);
        }
        // A 1% change over 480,000 frames initially moves by about
        // 4.2e-8 per frame. Adjacent f32 samples can coincide near 1.
        assert!((0..16).any(|_| {
            let before = env.level();
            env.advance(&timing) == before
        }));
        moving(&mut env);
        env.gate_off(&timing);
        moving(&mut env);
    }

    #[test]
    fn zero_decay_keeps_the_attack_peak_for_one_frame() {
        let timing = Adsr {
            attack_us: 2_000,
            sustain_percent: 0,
            release_us: 2_000,
            ..Adsr::GATE
        }
        .at_sample_period(0.001);
        let mut env = Envelope::IDLE;
        env.gate_on(&timing);
        for expected in [0.5, 1.0, 0.0] {
            assert_eq!(env.advance(&timing), expected);
        }
        assert!(env.is_gated());
        assert!(!env.is_idle());
        env.gate_off(&timing);
        assert!(env.is_idle());
    }
}
