//! Move each distinct beat once so a chord or an ordered slide stays together.
use crate::{Beat, BeatDuration, Shuffle};

/// Extend the transport's sixteenth shuffle continuously between clip ticks.
pub(super) fn swing(at: Beat, amount: Shuffle) -> Option<Beat> {
    if amount.amount() == 0 {
        return Some(at);
    }

    // Each eighth spans 1/2 beat. Measure the distance to its nearer edge
    // so the delay grows linearly to the midpoint and falls back to zero.
    let eighth = BeatDuration::new(1, 2)?;
    let phase = at.duration_since(Beat::ZERO)?.checked_rem(eighth)?;
    let remaining = Beat::ZERO
        .checked_add(eighth)?
        .duration_since(Beat::ZERO.checked_add(phase)?)?;

    // Full swing moves the midpoint from 1/4 to 1/3 beat. The extra 1/12
    // is one third of its distance to the edge, scaled by amount / 100.
    let delay = phase
        .min(remaining)
        .checked_scale(u32::from(amount.amount()), 300)?;
    at.checked_add(delay)
}

/// Jitter sorted unique positions between the fixed downbeat and phrase end.
pub(super) fn humanize(times: &mut [Beat], amount: BeatDuration, mut seed: u64) -> Option<()> {
    if amount == BeatDuration::ZERO || times.len() < 3 {
        return Some(());
    }

    // Keep the original left neighbor. Measuring against a shifted point
    // would feed its fractional offset into every subsequent calculation.
    let mut left = times[0];
    for i in 1..times.len().saturating_sub(1) {
        let at = times[i];
        let right = times[i.saturating_add(1)];

        // Choose one of 33 slots centered on 16. The outer slots use the
        // full available shift, and the center leaves the point unchanged.
        let slot = u32::try_from(draw(&mut seed) % 33).ok()?;
        let early = slot < 16;
        let gap = if early {
            at.duration_since(left)?
        } else {
            right.duration_since(at)?
        };

        // Even if two neighbors move toward one another, capping each
        // offset at one third of their gap leaves one third between them.
        let limit = amount.min(gap.checked_scale(1, 3)?);
        let shift = limit.checked_scale(slot.abs_diff(16), 16)?;
        times[i] = if early {
            let elapsed = at.duration_since(Beat::ZERO.checked_add(shift)?)?;
            Beat::ZERO.checked_add(elapsed)?
        } else {
            at.checked_add(shift)?
        };
        left = at;
    }
    Some(())
}

/// Vigna's fixed-increment [SplitMix](https://prng.di.unimi.it/splitmix.c).
/// Advance by the reference odd stride modulo 2^64, then mix high and low
/// bits using its two multiply-and-shift rounds. Zero is a valid seed.
fn draw(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut x = *seed;
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beat(n: u32, d: u32) -> Beat {
        Beat::new(n, d).expect("positive denominator")
    }

    #[test]
    fn swing_maps_both_sides_of_each_eighth_even_between_ticks() {
        let full = Shuffle::new(100).expect("full swing");
        assert_eq!(swing(beat(1, 7), full), Some(beat(4, 21)));
        assert_eq!(swing(beat(1, 4), full), Some(beat(1, 3)));
        assert_eq!(swing(beat(1, 3), full), Some(beat(7, 18)));
        assert_eq!(swing(beat(1, 2), full), Some(beat(1, 2)));
        assert_eq!(swing(beat(3, 4), full), Some(beat(5, 6)));
    }

    #[test]
    fn dense_jitter_is_repeatable_and_never_crosses_the_anchors() {
        let straight = [
            Beat::ZERO,
            beat(1, 3),
            beat(7, 20),
            beat(3, 4),
            Beat::whole(1),
        ];
        let shifted = |seed| {
            let mut times = straight;
            humanize(&mut times, BeatDuration::whole(1), seed).expect("small times");
            assert_eq!(times[0], straight[0]);
            assert_eq!(times[4], straight[4]);
            assert!(times.windows(2).all(|w| w[0] < w[1]));
            times
        };
        assert_eq!(shifted(0), shifted(0));
        assert_ne!(shifted(0), straight);
        assert_ne!(shifted(0), shifted(1));
    }
}
