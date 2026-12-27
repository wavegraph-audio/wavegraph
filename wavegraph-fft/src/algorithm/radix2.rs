//! In-place radix-2 FFT for a power-of-two block and a borrowed table.
//!
//! For a block of length N, let W = exp(-2 pi i / N). Splitting the
//! forward DFT into even and odd samples gives two half-length transforms
//! E and O. For 0 <= k < N/2, their contributions to bins k and k + N/2 are
//!
//! ```text
//! X[k]       = E[k] + W^k O[k]
//! X[k + N/2] = E[k] - W^k O[k].
//! ```
//!
//! The sign flips because W^(N/2) = -1. Apply the same split recursively
//! down to individual samples, then combine the halves from shortest to
//! longest. Each pair of outputs replaces the two inputs in place.
//!
//! This is the radix-2 specialization of Cooley and Tukey, [An Algorithm
//! for the Machine Calculation of Complex Fourier Series](https://doi.org/10.1090/S0025-5718-1965-0178586-1)
//! (1965), pp. 297-299.

#![forbid(unsafe_code)]

use core::fmt;
use num_complex::Complex;
use num_traits::Float;

use crate::{Direction, Fft, FftDirection, FftNum, Length, TwiddleTable, fft_helper, twiddles};

/// A caller-provided block length or twiddle table cannot form a radix-2 plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Radix2Error {
    /// The transform length must be a nonzero power of two.
    InvalidLength,
    /// The table must hold at least half the block length in complex values.
    TableTooShort,
}

impl fmt::Display for Radix2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength => f.write_str("radix-2 length must be a nonzero power of two"),
            Self::TableTooShort => f.write_str("radix-2 table needs at least N/2 complex values"),
        }
    }
}

impl core::error::Error for Radix2Error {}

/// An FFT that borrows its twiddles and needs no allocator or scratch.
///
/// For `N` complex samples, reserve `N / 2` complex values once. Plans
/// with different directions can share this table, even across audio
/// channels. Each call needs only the signal buffer. Both directions are
/// unnormalized, so divide by `N` once after a forward and inverse pair.
///
/// ```
/// use wavegraph_fft::{FftDirection, algorithm::Radix2, num_complex::Complex32};
///
/// let mut table = [Complex32::default(); 4];
/// let forward = Radix2::new(8, FftDirection::Forward, &mut table)?;
/// let inverse = forward.with_direction(FftDirection::Inverse);
///
/// // A constant signal contributes only to bin zero.
/// let mut block = [Complex32::new(0.25, 0.0); 8];
/// forward.process(&mut block).expect("valid transform dimensions");
/// assert_eq!(block[0].re, 2.0);
/// inverse.process(&mut block).expect("valid transform dimensions");
/// assert!(block.iter().all(|x| x.re / 8.0 == 0.25));
/// # Ok::<(), wavegraph_fft::algorithm::Radix2Error>(())
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Radix2<'a, T> {
    len: usize,
    roots: &'a [Complex<T>],
    direction: FftDirection,
}

impl<'a, T: FftNum + Float> Radix2<'a, T> {
    /// Precomputes the forward roots in the first `len / 2` entries of
    /// `table`. Trigonometric functions run only during construction.
    ///
    /// # Errors
    ///
    /// Returns [`Radix2Error::InvalidLength`] unless `len` is a nonzero
    /// power of two, or [`Radix2Error::TableTooShort`] if the table is too
    /// short. Either error leaves the entire table untouched.
    pub fn new(
        len: usize,
        direction: FftDirection,
        table: &'a mut [Complex<T>],
    ) -> Result<Self, Radix2Error> {
        if !len.is_power_of_two() {
            return Err(Radix2Error::InvalidLength);
        }
        let roots = table.get_mut(..len / 2).ok_or(Radix2Error::TableTooShort)?;

        // The second half of a period differs only in sign. The butterfly
        // supplies that sign, so storing the first half suffices.
        for (k, root) in roots.iter_mut().enumerate() {
            *root = twiddles::compute_twiddle(k, len, FftDirection::Forward);
        }
        Ok(Self {
            len,
            roots,
            direction,
        })
    }

    /// Borrows a precomputed table, which can also serve shorter transforms.
    ///
    /// A table for 2048 points covers 1024 points by reading every second
    /// root. Each smaller stage doubles that stride again.
    ///
    /// # Errors
    ///
    /// Returns [`Radix2Error::InvalidLength`] unless `len` is a nonzero
    /// power of two, or [`Radix2Error::TableTooShort`] for fewer than
    /// `len / 2` stored roots.
    pub fn from_table<const HALF: usize>(
        len: usize,
        direction: FftDirection,
        table: &'a TwiddleTable<T, HALF>,
    ) -> Result<Self, Radix2Error> {
        Self::from_roots(len, direction, table.as_slice())
    }

    // Codec plans also borrow roots built from stream metadata or
    // generated in build.rs. The largest transform fixes the grid.
    pub(crate) fn from_roots(
        len: usize,
        direction: FftDirection,
        roots: &'a [Complex<T>],
    ) -> Result<Self, Radix2Error> {
        if !len.is_power_of_two() || !roots.len().is_power_of_two() {
            return Err(Radix2Error::InvalidLength);
        }
        if len / 2 > roots.len() {
            return Err(Radix2Error::TableTooShort);
        }
        Ok(Self {
            len,
            roots,
            direction,
        })
    }

    // A real transform packs adjacent pairs into one complex sample.
    // The resulting FFT runs all but the last stage on the same grid.
    pub(crate) fn half_len(&self, direction: FftDirection) -> Self {
        debug_assert!(self.len >= 2);
        Self {
            len: self.len / 2,
            direction,
            ..*self
        }
    }

    pub(crate) fn final_roots(&self) -> (&'a [Complex<T>], usize) {
        debug_assert!(self.len >= 2);
        let (_, stride) = stage(self.roots.len(), (self.len / 2).trailing_zeros());
        (self.roots, stride)
    }

    /// Reuses this plan's table for either transform direction.
    #[must_use]
    pub fn with_direction(&self, direction: FftDirection) -> Self {
        Self { direction, ..*self }
    }

    /// Transforms consecutive blocks in place without any scratch buffer.
    ///
    /// # Errors
    ///
    /// Returns an error if the buffer ends with an incomplete block.
    pub fn process(&self, buffer: &mut [Complex<T>]) -> Result<(), crate::TransformError> {
        self.process_with_scratch(buffer, &mut [])
    }
}

// A table of H roots spans half a turn. At stage s, each half has
// 2^s bins, so the full width is 2 * 2^s and the stride is
// 2H / (2 * 2^s) = H >> s. This also covers a larger shared table.
#[inline]
fn stage(roots: usize, s: u32) -> (usize, usize) {
    (2 << s, roots >> s)
}

// Reverse the index bits for a block with N >= 2. Reversing the
// whole word puts those bits at the top, with zeros below them.
#[inline]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "a nontrivial block uses between one and usize::BITS - 1 index bits"
)]
fn reverse_index(i: usize, bits: u32) -> usize {
    i.reverse_bits() >> (usize::BITS - bits)
}

// The kernel needs only ring operations. Keep the floating-point bound
// on the public plan and allow exact integer checks of the same loop.
impl<T: FftNum> Radix2<'_, T> {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "k < m/2 and (m/2) * stride = roots.len(). Public plans use floating-point arithmetic."
    )]
    fn transform(&self, block: &mut [Complex<T>]) {
        let n = block.len();
        let bits = n.trailing_zeros();

        // Each even/odd split consumes the lowest remaining index bit.
        // Reversing just those bits puts the leaves in the order the
        // bottom-up stages need. Reversal is its own inverse, so swap
        // only at the smaller index. For N = 1 both loops are empty.
        for i in 1..n {
            let j = reverse_index(i, bits);
            if i < j {
                block.swap(i, j);
            }
        }

        // Combine two transforms of length m/2. The kth root lies at
        // index k * stride in the shared table, conjugated for synthesis.
        for s in 0..bits {
            let (m, stride) = stage(self.roots.len(), s);
            for group in block.chunks_exact_mut(m) {
                let (even, odd) = group.split_at_mut(m / 2);
                for (k, (a, b)) in even.iter_mut().zip(odd).enumerate() {
                    let w = self.roots[k * stride];
                    let w = match self.direction {
                        FftDirection::Forward => w,
                        FftDirection::Inverse => w.conj(),
                    };

                    // Save both contributions before overwriting the
                    // lower and upper bins with their sum and difference.
                    let e = *a;
                    let o = w * *b;
                    *a = e + o;
                    *b = e - o;
                }
            }
        }
    }
}

impl<T> Length for Radix2<'_, T> {
    fn len(&self) -> usize {
        self.len
    }
}

impl<T> Direction for Radix2<'_, T> {
    fn fft_direction(&self) -> FftDirection {
        self.direction
    }
}

impl<T: FftNum + Float> Fft<T> for Radix2<'_, T> {
    fn process_with_scratch(
        &self,
        buffer: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        fft_helper::fft_helper_inplace(buffer, scratch, self.len(), 0, |block, _| {
            self.transform(block);
            Ok(())
        })
    }

    fn process_outofplace_with_scratch(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        self.process_immutable_with_scratch(input, output, scratch)
    }

    fn process_immutable_with_scratch(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        fft_helper::fft_helper_immut(input, output, scratch, self.len(), 0, |src, dst, _| {
            dst.copy_from_slice(src);
            self.transform(dst);
            Ok(())
        })
    }

    fn get_inplace_scratch_len(&self) -> usize {
        0
    }
    fn get_outofplace_scratch_len(&self) -> usize {
        0
    }
    fn get_immutable_scratch_len(&self) -> usize {
        0
    }
}

#[cfg(kani)]
mod proofs;

#[cfg(test)]
mod tests {
    use super::*;
    use num_complex::Complex32;

    #[test]
    fn validate_the_table_before_writing_it() {
        let marker = Complex32::new(9.0, 8.0);
        let mut table = [marker; 3];
        for n in [0, 3, 6, usize::MAX] {
            assert_eq!(
                Radix2::new(n, FftDirection::Forward, &mut table).expect_err("invalid plan"),
                Radix2Error::InvalidLength
            );
        }
        assert_eq!(
            Radix2::new(8, FftDirection::Forward, &mut table).expect_err("invalid plan"),
            Radix2Error::TableTooShort
        );
        assert_eq!(table, [marker; 3]);

        let plan = Radix2::new(4, FftDirection::Inverse, &mut table).expect("two roots");
        assert_eq!(plan.len(), 4);
        assert_eq!(plan.fft_direction(), FftDirection::Inverse);
        assert_eq!(table[2], marker);
    }

    #[test]
    fn one_point_blocks_are_identities() {
        let plan = Radix2::new(1, FftDirection::Inverse, &mut []).expect("no roots");
        let mut block = [Complex32::new(3.0, -4.0); 2];
        plan.process(&mut block)
            .expect("valid transform dimensions");
        assert_eq!(block, [Complex32::new(3.0, -4.0); 2]);
    }
}
