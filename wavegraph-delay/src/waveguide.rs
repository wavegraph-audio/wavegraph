//! Propagation along an ideal string or acoustic tube. See Julius O. Smith III,
//! [Physical Modeling using Digital Waveguides](https://www.ee.columbia.edu/~dpwe/classes/e6820-2004-01/papers/Smith92-pmudw.pdf),
//! "Traveling-Wave Solution", Computer Music Journal 16(4), 1992.

use crate::DelayLine;

/// Two waves traveling in opposite directions along one uniform segment.
///
/// In one sample interval a traveling wave advances one spatial step.
/// An ideal lossless segment of N steps is therefore a pair of N-frame
/// delays. At a physical point the two displacement (or pressure) waves
/// add. To model several connected segments, collect [`arrivals`](Self::arrivals)
/// from all of them before [advancing](Self::advance) any of them.
///
/// Reflection, transmission, excitation, and losses belong to the caller.
/// In particular, a fixed string end inverts a displacement wave.
#[derive(Debug)]
pub struct Waveguide<'a> {
    rightward: DelayLine<'a>,
    leftward: DelayLine<'a>,
}

impl<'a> Waveguide<'a> {
    /// Split the storage equally between directions and clear both halves.
    /// Return `None` for an empty or odd-length slice.
    #[must_use]
    pub fn new(storage: &'a mut [f32]) -> Option<Self> {
        if !storage.len().is_multiple_of(2) {
            return None;
        }
        let (right, left) = storage.split_at_mut(storage.len() / 2);
        Some(Self {
            rightward: DelayLine::new(right)?,
            leftward: DelayLine::new(left)?,
        })
    }

    /// Travel time from one boundary to the other in samples.
    #[must_use]
    pub const fn one_way(&self) -> usize {
        self.rightward.capacity()
    }

    /// Waves arriving at the [left, right] ends on this frame.
    #[inline]
    #[must_use]
    pub fn arrivals(&self) -> [f32; 2] {
        let n = self.one_way();
        [self.leftward.read(n), self.rightward.read(n)]
    }

    /// Sum the two waves at an interior point before advancing. Return
    /// `None` at or beyond an endpoint, where the outgoing wave depends
    /// on the boundary condition the caller has yet to apply.
    #[inline]
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The pickup lies strictly between the boundaries"
    )]
    pub fn pickup(&self, position: usize) -> Option<f32> {
        // A point p steps from the left is N-p steps from the right. Tap
        // each wave at its own travel time to observe the same physical point.
        let n = self.one_way();
        if !(1..n).contains(&position) {
            return None;
        }
        Some(self.rightward.read(position) + self.leftward.read(n - position))
    }

    /// Launch one sample from each end and advance both waves by one step.
    #[inline]
    pub fn advance(&mut self, from_left: f32, from_right: f32) {
        self.rightward.write(from_left);
        self.leftward.write(from_right);
    }

    /// Remove waves traveling in either direction.
    pub fn clear(&mut self) {
        self.rightward.clear();
        self.leftward.clear();
    }
}
