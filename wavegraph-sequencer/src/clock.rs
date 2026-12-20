/// Rational audio clock at 32 ticks per quarter note.
///
/// The fractional sample survives block boundaries and tempo changes. Hosts
/// own the musical tick index and transport state; the clock does not impose
/// a clip length, track count or arrangement length. All per-span arithmetic
/// stays within 32 bits, including at the FM-1's 24 MHz / 544 sample rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Clock {
    threshold: u32,
    rate_denominator: u32,
    phase: u32,
    increment: u32,
}

impl Clock {
    /// Construct for `numerator / denominator` audio frames per second.
    /// The first tick is pending at frame zero. The initial tempo is 122 BPM.
    ///
    /// # Panics
    /// Panics if the denominator is zero, the sample rate is below 1 kHz,
    /// or the reduced ratio cannot fit the native-width phase accumulator.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The nonzero divisor is checked; positive integers have nonzero gcd."
    )]
    pub fn new(numerator: u32, denominator: u32) -> Self {
        assert!(
            denominator != 0 && numerator / denominator >= 1000,
            "the sequencer requires an audio sample rate of at least 1 kHz"
        );
        let divisor = gcd(numerator, denominator);
        let rate_denominator = denominator / divisor;
        let threshold = (numerator / divisor)
            .checked_mul(15)
            .expect("sequencer sample-rate numerator fits the 32-bit clock");
        let maximum_increment = rate_denominator
            .checked_mul(300 * 8)
            .expect("sequencer sample-rate denominator fits the 32-bit clock");
        assert!(
            threshold.checked_add(maximum_increment).is_some(),
            "sequencer phase plus one sample must fit the 32-bit clock"
        );
        Self {
            threshold,
            rate_denominator,
            phase: threshold,
            increment: 122 * rate_denominator * 8,
        }
    }

    /// Put the next downbeat at the first frame of the next rendered span.
    pub fn restart(&mut self) {
        self.phase = self.threshold;
    }

    /// Change tempo without discarding the fractional tick already elapsed.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The constructor bounded the maximum increment at 300 BPM."
    )]
    pub fn set_tempo(&mut self, bpm: u16) {
        self.increment = u32::from(bpm.clamp(30, 300)) * self.rate_denominator * 8;
    }

    /// Consume a tick pending at the current frame.
    ///
    /// Call before [`advance`](Self::advance), then dispatch the tick's events
    /// at that frame. At supported sample rates at most one tick is pending.
    #[must_use]
    #[allow(clippy::arithmetic_side_effects, reason = "Subtraction is guarded.")]
    pub fn take_tick(&mut self) -> bool {
        if self.phase < self.threshold {
            return false;
        }
        self.phase -= self.threshold;
        true
    }

    /// Advance through at most `available` frames, stopping at the next tick.
    ///
    /// Returns zero for an empty span or an unconsumed pending tick. A loop
    /// should consume the tick with [`take_tick`](Self::take_tick), dispatch
    /// its events, and advance again. No work is proportional to span length.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::missing_panics_doc,
        reason = "Each span ends at its next tick; construction bounded threshold + increment."
    )]
    pub fn advance(&mut self, available: usize) -> usize {
        if available == 0 || self.phase >= self.threshold {
            return 0;
        }
        let left = self.threshold - self.phase;
        let frames = match u32::try_from(available)
            .ok()
            .and_then(|frames| frames.checked_mul(self.increment))
        {
            Some(advance) if advance <= left => available,
            _ => {
                usize::try_from(left.div_ceil(self.increment)).expect("bounded by available frames")
            }
        };
        self.phase += u32::try_from(frames).expect("bounded by one tick") * self.increment;
        frames
    }

    /// Phase units per audio frame at the current tempo. One tick spans
    /// `phase().1` units. A host can use this ratio to share one musical
    /// timeline across several concurrent players.
    #[must_use]
    pub const fn increment(&self) -> u32 {
        self.increment
    }

    /// Raw fraction of a tick at the next frame, as `(numerator, denominator)`.
    ///
    /// The numerator can reach or slightly exceed the denominator while a
    /// tick awaits consumption. This lets a host derive an effect's phase
    /// without rounding the rational sample rate.
    #[must_use]
    pub const fn phase(&self) -> (u32, u32) {
        (self.phase, self.threshold)
    }

    /// Fractional tick at the last rendered frame, in units of 1/32 tick.
    /// Call after advancing a nonempty span and before consuming its next tick.
    #[must_use]
    pub fn last_fraction(&self) -> u8 {
        fraction_32(self.phase.saturating_sub(self.increment), self.threshold)
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "The remainder divisor is guarded by the loop condition."
)]
pub(crate) const fn gcd(mut left: u32, mut right: u32) -> u32 {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left
}

/// Exact floor(32 * phase / threshold) without wide arithmetic.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "phase is below threshold; each doubled remainder stays below threshold."
)]
fn fraction_32(mut phase: u32, threshold: u32) -> u8 {
    if let Some(scaled) = phase.checked_mul(32) {
        return u8::try_from(scaled / threshold).expect("one substep fraction");
    }
    let mut fraction = 0;
    for _ in 0..5 {
        fraction <<= 1;
        if phase >= threshold - phase {
            phase -= threshold - phase;
            fraction |= 1;
        } else {
            phase += phase;
        }
    }
    fraction
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "Bounded test fixtures.")]
mod tests {
    use super::*;

    #[test]
    fn rational_ticks_match_wide_reference_across_arbitrary_blocks() {
        for (num, den, bpm) in [(44_100, 1, 122), (24_000_000, 544, 137), (1000, 1, 300)] {
            for block in [1, 7, 128, 257, 16_384] {
                let mut clock = Clock::new(num, den);
                clock.set_tempo(bpm);
                let mut absolute = 0;
                let mut tick = 0_u64;
                while tick < 1025 {
                    let mut offset = 0;
                    while offset < block && tick < 1025 {
                        if clock.take_tick() {
                            let expected = (tick * u64::from(num) * 15)
                                .div_ceil(u64::from(bpm) * u64::from(den) * 8);
                            assert_eq!(
                                u64::try_from(absolute + offset).expect("test span"),
                                expected
                            );
                            tick += 1;
                        }
                        let frames = clock.advance(block - offset);
                        assert_ne!(frames, 0);
                        offset += frames;
                    }
                    absolute += block;
                }
            }
        }
    }

    #[test]
    fn native_phase_and_fraction_match_wide_reference() {
        for threshold in [1, 3, 11_250_000, u32::MAX - 40_800, u32::MAX] {
            for phase in [0, threshold / 3, threshold / 2, threshold - 1] {
                assert_eq!(
                    u64::from(fraction_32(phase, threshold)),
                    u64::from(phase) * 32 / u64::from(threshold)
                );
            }
        }
        let mut clock = Clock::new(24_000_000, 544);
        clock.set_tempo(122);
        assert_eq!(clock.threshold, 11_250_000);
        assert_eq!(clock.rate_denominator, 17);
        assert_eq!(clock.increment, 16_592);
        assert_eq!(size_of::<Clock>(), 16);
    }

    #[test]
    fn tempo_changes_and_frozen_spans_preserve_fractional_time() {
        let mut clock = Clock::new(44_100, 1);
        clock.set_tempo(120);
        assert!(clock.take_tick());
        assert_eq!(clock.advance(500), 500);
        let fraction = clock.phase();
        clock.set_tempo(60);
        assert_eq!(clock.phase(), fraction);
        assert_eq!(clock.advance(0), 0);
        assert_eq!(clock.phase(), fraction);
        assert_eq!(clock.advance(1000), 379);
        assert!(clock.take_tick());
        clock.restart();
        assert_eq!(clock.advance(1000), 0);
        assert!(clock.take_tick());
        assert_eq!(clock.phase().0, 0);
    }
}
