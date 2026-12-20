//! Exact positions and spans in quarter notes. Reduce each fraction to lowest
//! terms so equal musical times compare and hash alike across subdivisions.

use crate::clock::gcd;
use core::{cmp::Ordering, num::NonZeroU32};

/// A position measured from the first downbeat, with one beat per quarter note.
///
/// A position plus a [duration](BeatDuration) gives another position. Keep both
/// in beats until rendering so a tempo change can move future events in time.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Beat(BeatDuration);

impl From<BeatDuration> for Beat {
    fn from(elapsed: BeatDuration) -> Self {
        Self(elapsed)
    }
}

impl Beat {
    /// The first downbeat.
    pub const ZERO: Self = Self::whole(0);

    /// The position after `beats` complete quarter notes.
    #[must_use]
    pub const fn whole(beats: u32) -> Self {
        Self(BeatDuration::whole(beats))
    }

    /// Position at `numerator / denominator` beats, or `None` for a zero denominator.
    #[must_use]
    pub const fn new(numerator: u32, denominator: u32) -> Option<Self> {
        match BeatDuration::new(numerator, denominator) {
            Some(elapsed) => Some(Self(elapsed)),
            None => None,
        }
    }

    /// Numerator of the reduced beat position.
    #[must_use]
    pub const fn numerator(self) -> u32 {
        self.0.numerator()
    }

    /// Positive denominator of the reduced beat position.
    #[must_use]
    pub const fn denominator(self) -> u32 {
        self.0.denominator()
    }

    /// Advance by a span, returning `None` if either reduced term exceeds `u32`.
    #[must_use]
    pub fn checked_add(self, duration: BeatDuration) -> Option<Self> {
        self.0.combine(duration, u64::checked_add).map(Self)
    }

    /// Time elapsed since `earlier`, or `None` for a negative or unrepresentable span.
    #[must_use]
    pub fn duration_since(self, earlier: Self) -> Option<BeatDuration> {
        self.0.combine(earlier.0, u64::checked_sub)
    }
}

/// A nonnegative span in quarter notes, stored as a reduced fraction.
///
/// For example, three eighth-note triplets span one beat exactly.
///
/// ```
/// use wavegraph_sequencer::{Beat, BeatDuration};
///
/// let triplet = BeatDuration::new(1, 3).expect("positive denominator");
/// let start = Beat::whole(4);
/// let span = triplet.checked_mul(3).expect("one beat");
/// assert_eq!(start.checked_add(span), Some(Beat::whole(5)));
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BeatDuration {
    numerator: u32,
    denominator: NonZeroU32,
}

impl BeatDuration {
    /// An empty span.
    pub const ZERO: Self = Self::whole(0);

    /// A span of `beats` complete quarter notes.
    #[must_use]
    pub const fn whole(beats: u32) -> Self {
        Self {
            numerator: beats,
            denominator: NonZeroU32::MIN,
        }
    }

    /// A span of `numerator / denominator` beats, or `None` for a zero denominator.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The gcd divides the positive denominator and is therefore positive."
    )]
    pub const fn new(numerator: u32, denominator: u32) -> Option<Self> {
        if denominator == 0 {
            return None;
        }

        // Cancelling every shared factor also gives zero its unique form 0/1.
        let divisor = gcd(numerator, denominator);
        match NonZeroU32::new(denominator / divisor) {
            Some(denominator) => Some(Self {
                numerator: numerator / divisor,
                denominator,
            }),
            None => None,
        }
    }

    /// Numerator of the reduced span.
    #[must_use]
    pub const fn numerator(self) -> u32 {
        self.numerator
    }

    /// Positive denominator of the reduced span.
    #[must_use]
    pub const fn denominator(self) -> u32 {
        self.denominator.get()
    }

    /// Repeat the span `count` times, or return `None` if the reduced numerator exceeds `u32`.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The gcd divides a positive denominator."
    )]
    pub fn checked_mul(self, count: u32) -> Option<Self> {
        // Only count can share factors with the reduced denominator. Cancel
        // them before multiplying so an intermediate product cannot overflow.
        let divisor = gcd(count, self.denominator());
        Some(Self {
            numerator: self.numerator.checked_mul(count / divisor)?,
            denominator: NonZeroU32::new(self.denominator() / divisor)?,
        })
    }

    /// Scale the span by `numerator / denominator`, returning `None` for a zero
    /// denominator or if either reduced term exceeds `u32`.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The product of two u32 values fits in u64."
    )]
    pub fn checked_scale(self, numerator: u32, denominator: u32) -> Option<Self> {
        // Scaling a/b by c/d gives (a*c)/(b*d). Keep the denominator
        // factored so we can cancel against the entire product a*c.
        let product = u64::from(self.numerator) * u64::from(numerator);
        Self::from_product(product, self.denominator(), denominator)
    }

    /// The position within a repeating period, in `[0, period)`. Returns
    /// `None` for a zero period or if either reduced term exceeds `u32`.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Each cross product of two u32 values fits in u64."
    )]
    pub fn checked_rem(self, period: Self) -> Option<Self> {
        // In units of 1/(b*d) beats, span a/b and period c/d measure
        // a*d and c*b respectively. Take the integer remainder in those
        // units so even a fractional period wraps without rounding.
        let span = u64::from(self.numerator) * u64::from(period.denominator());
        let cycle = u64::from(period.numerator) * u64::from(self.denominator());
        Self::from_product(
            span.checked_rem(cycle)?,
            self.denominator(),
            period.denominator(),
        )
    }

    /// Reduce n/(a*b) before narrowing either term to u32.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "checked_rem rejects a zero factor, so its gcd is positive."
    )]
    fn from_product(mut n: u64, a: u32, b: u32) -> Option<Self> {
        // Each factor f fits in u32, as does n mod f. Use the identity
        // gcd(n, f) = gcd(n mod f, f) to cancel one factor at a time.
        // Dividing n can never restore a factor we already cancelled.
        let mut denominator = 1_u32;
        for factor in [a, b] {
            let remainder = n.checked_rem(u64::from(factor))?;
            let divisor = gcd(u32::try_from(remainder).ok()?, factor);
            n /= u64::from(divisor);
            denominator = denominator.checked_mul(factor / divisor)?;
        }
        Some(Self {
            numerator: u32::try_from(n).ok()?,
            denominator: NonZeroU32::new(denominator)?,
        })
    }

    /// Add or subtract two reduced fractions on their least common denominator.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Divisors are positive and each cross product of two u32 values fits in u64."
    )]
    fn combine(self, other: Self, op: impl FnOnce(u64, u64) -> Option<u64>) -> Option<Self> {
        // Write the inputs as a/(g*p) and b/(g*q), with g the gcd of
        // their denominators. The common denominator is then g*p*q.
        let g = gcd(self.denominator(), other.denominator());
        let p = self.denominator() / g;
        let q = other.denominator() / g;

        // The combined numerator n = a*q +/- b*p can overflow u64 only
        // when g = 1. Otherwise p and q are both smaller than 2^31.
        let n = op(
            u64::from(self.numerator) * u64::from(q),
            u64::from(other.numerator) * u64::from(p),
        )?;

        // Since a*q is coprime to p and b*p to q, only g can cancel
        // against n. Find gcd(n, g) from n mod g, which fits in u32.
        let divisor = gcd(u32::try_from(n % u64::from(g)).ok()?, g);
        let denominator = p.checked_mul(other.denominator() / divisor)?;
        Some(Self {
            numerator: u32::try_from(n / u64::from(divisor)).ok()?,
            denominator: NonZeroU32::new(denominator)?,
        })
    }
}

impl Ord for BeatDuration {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Each product of two u32 values fits in u64."
    )]
    fn cmp(&self, other: &Self) -> Ordering {
        // Both denominators are positive, so multiplying by their product
        // preserves order, even when two positions land on the same frame.
        let left = u64::from(self.numerator) * u64::from(other.denominator());
        let right = u64::from(other.numerator) * u64::from(self.denominator());
        left.cmp(&right)
    }
}

impl PartialOrd for BeatDuration {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractions_have_one_representation_and_an_exact_order() {
        assert_eq!(Beat::new(0, 0), None);
        assert_eq!(BeatDuration::new(1, 0), None);
        assert_eq!(Beat::new(0, u32::MAX), Some(Beat::ZERO));
        assert_eq!(BeatDuration::new(6, 9), BeatDuration::new(2, 3));

        // The cross products differ by one, beyond the precision of f64.
        let earlier = Beat::new(u32::MAX, u32::MAX - 1).expect("valid fraction");
        let later = Beat::new(u32::MAX - 1, u32::MAX - 2).expect("valid fraction");
        assert!(earlier < later);
    }

    #[test]
    fn combining_subdivisions_preserves_the_original_duration() {
        let start = Beat::new(1, 6).expect("sixth");
        let span = BeatDuration::new(5, 12).expect("five twelfths");
        let end = start.checked_add(span).expect("small sum");
        assert_eq!(end, Beat::new(7, 12).expect("seven twelfths"));
        assert_eq!(end.duration_since(start), Some(span));
        assert_eq!(start.duration_since(end), None);
        assert_eq!(start.duration_since(start), Some(BeatDuration::ZERO));
        assert_eq!(span.checked_mul(0), Some(BeatDuration::ZERO));
    }

    #[test]
    fn scaling_checks_only_the_reduced_product() {
        let third = BeatDuration::new(1, 3).expect("triplet");
        assert_eq!(third.checked_scale(6, 4), BeatDuration::new(1, 2));
        assert_eq!(third.checked_scale(0, 1), Some(BeatDuration::ZERO));
        assert_eq!(third.checked_scale(1, 0), None);
        assert_eq!(third.checked_scale(1, u32::MAX), None);
        let long = BeatDuration::new(u32::MAX, 2).expect("half beats");
        assert_eq!(
            long.checked_scale(2, u32::MAX),
            Some(BeatDuration::whole(1))
        );
        assert_eq!(long.checked_scale(3, 1), None);
    }

    #[test]
    fn fractional_periods_wrap_exactly() {
        let third = BeatDuration::new(1, 3).expect("triplet");
        let half = BeatDuration::new(1, 2).expect("eighth");
        assert_eq!(half.checked_rem(third), BeatDuration::new(1, 6));
        assert_eq!(third.checked_rem(half), Some(third));
        assert_eq!(third.checked_rem(third), Some(BeatDuration::ZERO));
        assert_eq!(third.checked_rem(BeatDuration::ZERO), None);

        // Both cross products exceed u32, but the remainder is one unit.
        let span = BeatDuration::new(u32::MAX - 2, u32::MAX).expect("odd numerator");
        let period = BeatDuration::new(2, u32::MAX).expect("even numerator");
        assert_eq!(span.checked_rem(period), BeatDuration::new(1, u32::MAX));

        // The remainder 1/(65536*65537) has no u32 denominator.
        let span = BeatDuration::new(1, 65_536).expect("valid span");
        let period = BeatDuration::new(1, 65_537).expect("valid period");
        assert_eq!(span.checked_rem(period), None);
    }

    #[test]
    fn only_the_reduced_terms_need_to_fit() {
        // The common denominator is six billion, but the numerator cancels five.
        let start = Beat::new(1, 2_000_000_000).expect("valid fraction");
        let span = BeatDuration::new(1, 3_000_000_000).expect("valid fraction");
        assert_eq!(start.checked_add(span), Beat::new(1, 1_200_000_000));

        let long = BeatDuration::new(u32::MAX, 2).expect("half beats");
        assert_eq!(long.checked_mul(2), Some(BeatDuration::whole(u32::MAX)));
        assert_eq!(long.checked_mul(3), None);
        assert_eq!(Beat::whole(u32::MAX).checked_add(span), None);

        let left = Beat::new(u32::MAX, u32::MAX - 1).expect("valid fraction");
        let right = BeatDuration::new(u32::MAX - 1, u32::MAX).expect("valid fraction");
        assert_eq!(left.checked_add(right), None);

        // The difference has numerator one, but 65536 * 65537 exceeds u32.
        let end = Beat::new(1, 65_536).expect("valid fraction");
        let start = Beat::new(1, 65_537).expect("valid fraction");
        assert_eq!(end.duration_since(start), None);
    }
}
