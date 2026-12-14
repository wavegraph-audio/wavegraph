//! Piecewise linear envelopes with a held final level and a release to zero.
//!
//! A note can have more than one peak. Give each ramp a duration and a
//! target level in [`Timing`]. A voice moves from one target to the next
//! until it reaches the last one or the player lifts the key. Key-up
//! starts a new ramp from the level the voice has reached so far.
//!
//! Share the timing across a chord and give each key its own [`Envelope`].
//! Each voice remembers its current slope and destination. An edit to the
//! shared timing takes effect as each voice enters its next segment.
//! [`Timing::mks50`] shows how this shapes a Hoover stab.

use crate::Cursor;

/// A linear ramp to a target level over a whole number of samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    /// Duration in frames. Zero applies the target immediately on entry.
    pub frames: u32,
    /// Level at the end of the ramp.
    pub target: f32,
}

/// A contour shared by voices. Each voice latches a segment when it enters it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing<const N: usize> {
    /// Ramps played in order from key-down. The last target holds until release.
    pub stages: [Segment; N],
    /// Duration of the ramp from the current level to silence on key-up.
    pub release_frames: u32,
}

impl Timing<3> {
    /// Prepare an Alpha Juno / MKS-50 contour from four times and three levels.
    ///
    /// In [Roland's envelope diagram][manual], T1 takes the level from zero
    /// to L1, T2 from L1 to L2, and T3 from L2 to L3. Hold L3 until key-up.
    /// T4 takes the current level back to zero, even if key-up interrupts T2.
    ///
    /// WaveGraph clamps each control to 127. For a time setting `t`, the
    /// duration in seconds is `8 * (t / 127)^3`. Halfway up the scale gives
    /// about one second, leaving fine control over short attacks. The cubic,
    /// eight-second maximum, and linear ramps are modeling choices. Roland
    /// skips T2 or T3 between equal levels. Here the level stays flat for
    /// the programmed duration, which can delay the next change.
    ///
    /// Supply `sample_period` in seconds per frame. A nonpositive or
    /// nonfinite period makes every stage instantaneous.
    ///
    /// # Catch the sweep just before its peak
    ///
    /// At 120 BPM a sixteenth note lasts `60 / 120 / 4 = 0.125` seconds.
    /// At 48 kHz that's 6,000 frames. In WaveGraph's [Dominator preset],
    /// T1 takes 1,500 frames and T2 takes 4,572. A sixteenth cuts the rise
    /// short by 72 frames. The level has covered 4,500 of the 4,572 steps
    /// from L1 to L2, giving `(24 + (127 - 24) * 4500 / 4572) / 127`,
    /// about 0.987. Hold for two beats and the sweep settles at L3.
    ///
    /// ```rust
    /// use wavegraph_envelopes::linear::{Envelope, Timing};
    ///
    /// let timing = Timing::mks50([20, 29, 49, 40], [24, 127, 87], 1.0 / 48_000.0);
    /// assert_eq!(timing.stages[0].frames + timing.stages[1].frames, 6_072);
    ///
    /// // Change only the instant of key-up. Read the level where T4
    /// // begins, then check that both tails last the full release time.
    /// let release_from = |frames| {
    ///     let mut env = Envelope::IDLE;
    ///     env.strike(&timing);
    ///     for _ in 0..frames {
    ///         env.advance(&timing);
    ///     }
    ///
    ///     env.release(&timing);
    ///     let start = env.level();
    ///     for _ in 1..timing.release_frames {
    ///         env.advance(&timing);
    ///     }
    ///     assert!(!env.is_idle());
    ///     assert_eq!(env.advance(&timing), 0.0);
    ///     assert!(env.is_idle());
    ///     start
    /// };
    ///
    /// assert!((release_from(6_000) - 0.987).abs() < 0.001);
    /// assert_eq!(release_from(48_000), 87.0 / 127.0);
    /// ```
    ///
    /// [manual]: https://cdn.roland.com/assets/media/pdf/JUNO-1_OM.pdf#page=27
    /// [Dominator preset]: https://docs.rs/wavegraph-hoover/latest/wavegraph_hoover/struct.Patch.html#associatedconstant.DOMINATOR
    #[must_use]
    pub fn mks50(times: [u8; 4], levels: [u8; 3], sample_period: f32) -> Self {
        // Normalize the seven-bit panel time to x in [0, 1]. Dividing
        // 8*x^3 seconds by seconds per frame gives the frame count.
        // Counts are nonnegative, so adding 0.5 before truncation rounds
        // to the nearest frame. A very short stage can take zero frames.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let frames = if sample_period > 0.0 && sample_period.is_finite() {
            times.map(|t| {
                let x = f32::from(t.min(127)) / 127.0;
                (8.0 * x * x * x / sample_period + 0.5) as u32
            })
        } else {
            [0; 4]
        };

        // Each key-down time has a matching level, scaled to unit height.
        // T4 always ends at zero, so only its duration needs storing.
        Self {
            stages: core::array::from_fn(|i| Segment {
                frames: frames[i],
                target: f32::from(levels[i].min(127)) / 127.0,
            }),
            release_frames: frames[3],
        }
    }
}

/// Per-voice state for `N` key-down ramps. Its size is independent of `N`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Envelope<const N: usize> {
    cursor: Cursor<N>,
    target: f32,
    delta: f32,
}

impl<const N: usize> Envelope<N> {
    /// A released voice at silence.
    pub const IDLE: Self = Self {
        cursor: Cursor::IDLE,
        target: 0.0,
        delta: 0.0,
    };

    /// Current level without advancing the clock.
    #[must_use]
    pub const fn level(&self) -> f32 {
        self.cursor.level
    }

    /// Whether the key is held, including during a ramp or a silent hold.
    #[must_use]
    pub fn is_gated(&self) -> bool {
        self.cursor.gated()
    }

    /// Whether the entire release has elapsed and the voice can be reclaimed.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        !self.is_gated() && self.cursor.left == 0
    }

    /// The latched level once all key-down ramps have finished.
    #[must_use]
    pub fn held_level(&self) -> Option<f32> {
        (self.cursor.stage == Cursor::<N>::HOLD).then_some(self.level())
    }

    /// Restart the contour from zero, even during a held note or a release.
    pub fn strike(&mut self, timing: &Timing<N>) {
        *self = Self::IDLE;
        self.cursor.stage = 0;
        self.enter(timing);
    }

    /// Release from the current level. Repeated key-ups leave the tail alone.
    pub fn release(&mut self, timing: &Timing<N>) {
        // Keep the last sample's level. Redirect only the destination
        // and clock, once, so another key-up cannot extend the tail.
        if self.is_gated() {
            self.cursor.stage = Cursor::<N>::RELEASE;
            self.enter(timing);
        }
    }

    /// Advance one frame. Any zero-length stages after this endpoint also
    /// take effect before the sample is returned.
    pub fn advance(&mut self, timing: &Timing<N>) -> f32 {
        // Repeated additions can accumulate roundoff. The cursor adds
        // delta on interior frames and writes the exact target on the
        // last frame so the next slope starts from the intended level.
        if self.cursor.left != 0 {
            self.cursor
                .advance(self.target, |level, _| level + self.delta);

            // Enter the next segment on this boundary. Only a ramp with
            // positive duration needs another tick of the sample clock.
            if self.cursor.left == 0 && self.cursor.next_stage() {
                self.enter(timing);
            }
        }
        self.level()
    }

    #[allow(clippy::cast_precision_loss, reason = "Linear ramps use f32 levels.")]
    fn enter(&mut self, timing: &Timing<N>) {
        loop {
            // The first N stages have explicit targets. Beyond them a
            // held voice keeps its last level, and a released one heads
            // for zero regardless of which stage key-up interrupted.
            let segment = match timing.stages.get(self.cursor.stage) {
                Some(&segment) => segment,
                None if !self.is_gated() => Segment {
                    frames: timing.release_frames,
                    target: 0.0,
                },
                None => return, // Hold the last level.
            };

            // For a ramp from a to b over F frames, the level after k
            // ticks is a + k*(b - a)/F. Save (b - a)/F as delta so each
            // interior frame needs just one addition.
            self.cursor.left = segment.frames;
            self.target = segment.target;
            if segment.frames != 0 {
                self.delta = (segment.target - self.level()) / segment.frames as f32;
                return;
            }

            // An instantaneous stage spends no frames. Land on its target
            // and follow any other zero-duration stages on the same tick.
            self.cursor.level = segment.target;
            if !self.cursor.next_stage() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valley_then_second_peak_holds_until_key_up() {
        let t = Timing {
            stages: [1.0, 0.25, 0.75].map(|target| Segment { frames: 2, target }),
            release_frames: 2,
        };
        let mut env = Envelope::IDLE;
        env.strike(&t);
        for expected in [0.5, 1.0, 0.625, 0.25, 0.5, 0.75, 0.75] {
            assert_eq!(env.advance(&t), expected);
        }
        env.release(&t);
        assert_eq!(env.advance(&t), 0.375);
        assert_eq!(env.advance(&t), 0.0);
        assert!(env.is_idle());
    }

    #[test]
    fn early_key_up_and_zero_length_segments() {
        let t = Timing {
            stages: [
                Segment {
                    frames: 0,
                    target: 1.0,
                },
                Segment {
                    frames: 0,
                    target: 0.0,
                },
                Segment {
                    frames: 4,
                    target: 1.0,
                },
            ],
            release_frames: 2,
        };
        let mut env = Envelope::IDLE;
        env.strike(&t);
        assert_eq!(env.advance(&t), 0.25);
        env.release(&t);
        assert_eq!(env.advance(&t), 0.125);
        env.release(&t);
        assert_eq!(env.advance(&t), 0.0);
        assert!(env.is_idle());
    }

    #[test]
    fn edits_latch_on_entry_including_at_an_instantaneous_boundary() {
        let mut t = Timing {
            stages: [Segment {
                frames: 4,
                target: 1.0,
            }; 2],
            release_frames: 2,
        };
        let mut env = Envelope::IDLE;
        env.strike(&t);
        assert_eq!(env.advance(&t), 0.25);
        t.stages[0] = Segment {
            frames: 2,
            target: 0.25,
        };
        t.stages[1] = Segment {
            frames: 0,
            target: 0.75,
        };
        assert_eq!(env.advance(&t), 0.5);
        assert_eq!(env.advance(&t), 0.75);
        assert_eq!(env.held_level(), None);
        assert_eq!(env.advance(&t), 0.75);
        t.stages[1].target = 0.0;
        assert_eq!(env.advance(&t), 0.75);
        assert_eq!(env.held_level(), Some(0.75));
        env.release(&t);
        assert_eq!(env.advance(&t), 0.375);
        env.strike(&t);
        assert_eq!(env.advance(&t), 0.125);
        t.release_frames = 0;
        env.release(&t);
        assert!(env.is_idle());
    }

    #[test]
    fn empty_contour_holds_silence_until_its_release_finishes() {
        let t = Timing {
            stages: [],
            release_frames: 2,
        };
        let mut env = Envelope::IDLE;
        env.strike(&t);
        assert_eq!(env.held_level(), Some(0.0));
        env.release(&t);
        assert_eq!(env.advance(&t), 0.0);
        assert!(!env.is_idle());
        assert_eq!(env.advance(&t), 0.0);
        assert!(env.is_idle());
    }

    #[test]
    fn mks50_converts_panel_times_and_clamps_levels() {
        let t = Timing::mks50([20, 29, 49, 255], [24, 127, 255], 0.001);
        assert_eq!(t.stages.map(|s| s.frames), [31, 95, 459]);
        assert_eq!(t.stages.map(|s| s.target), [24.0 / 127.0, 1.0, 1.0]);
        assert_eq!(t.release_frames, 8_000);
    }
}
