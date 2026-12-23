#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod filter;
mod string;
mod waveguide;

pub use filter::{AllpassFilter, CombFilter};
pub use string::{FixedKarplusStrong, KarplusStrong, ResampledString, StringPitch};
pub use waveguide::Waveguide;

/// A circular history with one write cursor and any number of read taps.
///
/// At the start of frame `n`, a delay of `k` returns `x[n-k]` for
/// `1 <= k <= capacity`. Read all taps before calling [`write`](Self::write)
/// once per frame. A zero-latency path uses the current input directly.
///
/// Offsets count back from the write cursor. Offset zero addresses the
/// slot about to be replaced, i.e. the oldest sample, one whole lap ago.
/// Longer delays saturate at that oldest sample.
#[derive(Debug)]
pub struct DelayLine<'a, T = f32> {
    samples: &'a mut [T],
    next: usize,
}

impl<'a, T: Copy + Default> DelayLine<'a, T> {
    /// Fill the storage with the sample type's default value. An empty
    /// slice has no previous frame and returns `None`.
    #[must_use]
    pub fn new(storage: &'a mut [T]) -> Option<Self> {
        let mut line = Self::from_history(storage)?;
        line.clear();
        Some(line)
    }

    /// Restore the initial cursor and fill every slot with `T::default()`.
    pub fn clear(&mut self) {
        self.samples.fill(T::default());
        self.next = 0;
    }
}

impl<'a, T: Copy> DelayLine<'a, T> {
    /// Borrow an existing history ordered oldest to newest without clearing
    /// or copying it. Return `None` for an empty slice.
    #[must_use]
    pub fn from_history(samples: &'a mut [T]) -> Option<Self> {
        if samples.is_empty() {
            return None;
        }
        Some(Self { samples, next: 0 })
    }

    /// Number of stored frames, also the longest distinct delay.
    #[inline]
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.samples.len()
    }

    #[inline]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The offset is bounded by the nonempty ring"
    )]
    fn index(&self, frames: usize) -> usize {
        // The tap is (next - frames) mod N. With frames at most N, one
        // conditional wrap suffices even for a non-power-of-two line.
        let n = self.capacity();
        debug_assert!(frames <= n);
        if self.next >= frames {
            self.next - frames
        } else {
            n - (frames - self.next)
        }
    }

    /// Read a sample without advancing. One frame back is the last write.
    #[inline]
    #[must_use]
    pub fn read(&self, frames: usize) -> T {
        self.samples[self.index(frames.min(self.capacity()))]
    }

    /// Read the sample at this offset and its older neighbor. Both taps
    /// saturate at capacity. Use this to decode stored samples before
    /// interpolation or to apply your own fixed-point weights.
    #[inline]
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The predecessor wraps at the start of a nonempty ring"
    )]
    pub fn read_pair(&self, frames: usize) -> (T, T) {
        if frames >= self.capacity() {
            let oldest = self.samples[self.next];
            return (oldest, oldest);
        }

        // Moving one frame further into the past steps one slot left.
        // Reuse the first index even when the pair straddles the seam.
        let index = self.index(frames);
        let older = if index == 0 { self.capacity() } else { index } - 1;
        (self.samples[index], self.samples[older])
    }

    /// Replace the oldest frame, then advance the sample clock by one.
    #[inline]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The next write index is always strictly below capacity"
    )]
    pub fn write(&mut self, sample: T) {
        self.samples[self.next] = sample;
        self.next += 1;
        if self.next == self.capacity() {
            self.next = 0;
        }
    }
}

impl<T: Copy + Into<f32>> DelayLine<'_, T> {
    /// Linearly interpolate a circular offset in frames. For PCM storage
    /// the result is in PCM counts, without normalization.
    ///
    /// Keep the delay in `1..=capacity` for a causal tap. Between zero and
    /// one the ring joins the oldest sample to the newest. Out-of-range
    /// or non-finite offsets select the oldest sample.
    #[inline]
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "Nonnegative delays truncate to the whole tap. Above 2^24, f32 offsets are already whole numbers."
    )]
    pub fn read_frac(&self, frames: f32) -> f32 {
        if !frames.is_finite() || frames < 0.0 {
            return self.samples[self.next].into();
        }

        // With delay k + r, the sampling instant lies r of the way from
        // x[n-k] toward x[n-k-1]. Whole offsets need only the first tap.
        let whole = frames as usize;
        let fraction = frames - whole as f32;
        let (newer, older) = self.read_pair(whole);
        let a = newer.into();
        if fraction == 0.0 {
            return a;
        }

        // (1-r)*a + r*b = a + r*(b-a). Convert before subtracting so
        // opposite full-scale i16 samples cannot overflow. Interpolation
        // attenuates treble, most strongly halfway between the taps.
        let b = older.into();
        a + (b - a) * fraction
    }
}
