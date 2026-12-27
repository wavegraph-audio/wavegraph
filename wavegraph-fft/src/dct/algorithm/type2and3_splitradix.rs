//! Split a type-II transform into one transform of length N/2 and
//! two of length N/4. Transpose those stages for type III.
//!
//! The recursion follows [RustDCT's split-radix implementation](https://github.com/ejmahler/rust_dct/blob/f13431b2adefe172f38f9dbbde51f2e86a0b6f2c/src/algorithm/type2and3_splitradix.rs).

use alloc::{boxed::Box, sync::Arc};
use core::fmt;
use num_complex::Complex;

use super::type2and3_butterflies::negate_odd;
use super::type4_convert_to_type3::recursive_scratch_len;
use crate::dct::{
    Dct2, Dct3, DctNum, Dst2, Dst3, RequiredScratch, TransformType2And3, checked_scratch, twiddles,
};
use crate::{Length, TransformError};

/// Power-of-two DCT-II, DCT-III, DST-II, and DST-III.
pub struct Type2And3SplitRadix<T> {
    half: Arc<dyn TransformType2And3<T> + Send + Sync>,
    quarter: Arc<dyn TransformType2And3<T> + Send + Sync>,
    twiddles: Box<[Complex<T>]>,
    scratch_len: usize,
}

impl<T> fmt::Debug for Type2And3SplitRadix<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Type2And3SplitRadix")
            .field("len", &self.len())
            .field("scratch_len", &self.scratch_len)
            .finish_non_exhaustive()
    }
}

impl<T: DctNum> Type2And3SplitRadix<T> {
    /// Builds a length-N transform using plans for N/2 and N/4.
    ///
    /// # Errors
    ///
    /// Returns an error if the sizes disagree, N is not a power of two of at
    /// least four, or the length calculations exceed the address space.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the checked period bounds all block and twiddle indices"
    )]
    pub fn new(
        half: Arc<dyn TransformType2And3<T> + Send + Sync>,
        quarter: Arc<dyn TransformType2And3<T> + Send + Sync>,
    ) -> Result<Self, TransformError> {
        let q = quarter.len();
        if !q.is_power_of_two() {
            return Err(TransformError::InvalidLength);
        }
        let period = crate::dct::period(q, 16)?;
        if half.len() != 2 * q {
            return Err(TransformError::LengthMismatch);
        }
        let largest = half.get_scratch_len().max(quarter.get_scratch_len());
        let scratch_len = recursive_scratch_len::<T>(4 * q, largest)?;

        // Each angle theta_j = pi (j+1/2)/N corresponds to the
        // (2j+1)th root of unity of order 4N = 16q.
        let twiddles = (0..q)
            .map(|j| twiddles::single_twiddle(2 * j + 1, period).conj())
            .collect();
        Ok(Self {
            half,
            quarter,
            twiddles,
            scratch_len,
        })
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "all indices are bounded by N = 4q and the rotations use real samples"
    )]
    fn type2(&self, buffer: &mut [T], scratch: &mut [T]) -> Result<(), TransformError> {
        let n = self.len();
        let h = n / 2;
        let q = n / 4;
        let (data, extra) = scratch.split_at_mut(n);
        let (even, odd) = data.split_at_mut(h);
        let (cosine, sine) = odd.split_at_mut(q);

        // Reflect about the midpoint. At even k the angles k theta_j
        // and k(pi - theta_j) have the same cosine, so their sums
        // feed an N/2-point DCT-II. Odd k use their differences.
        for (j, &w) in self.twiddles.iter().enumerate() {
            let (a, b) = (buffer[j], buffer[n - 1 - j]);
            let (c, d) = (buffer[h - 1 - j], buffer[h + j]);
            even[j] = a + b;
            even[h - 1 - j] = c + d;

            // Expand cos((4m +/- 1) theta_j) about 4m theta_j.
            // The two coefficients below multiply cos(4m theta_j)
            // and +/- sin(4m theta_j) respectively. Fold the DST-II
            // sign change and reflection into the second DCT-II.
            let x = a - b;
            let y = c - d;
            cosine[j] = x * w.re + y * w.im;
            let s = y * w.re - x * w.im;
            sine[q - 1 - j] = if j % 2 == 0 { s } else { -s };
        }

        // The input has been fully consumed, so all three transforms
        // can reuse it if their scratch fits in the original block.
        let work = if extra.is_empty() {
            &mut *buffer
        } else {
            extra
        };
        self.half.process_dct2_with_scratch(even, work)?;
        self.quarter.process_dct2_with_scratch(cosine, work)?;
        self.quarter.process_dct2_with_scratch(sine, work)?;

        // Interleave the three results. The sine coefficient vanishes
        // at m=0 and the cosine coefficient vanishes at m=q.
        for (out, &value) in buffer.iter_mut().step_by(2).zip(even.iter()) {
            *out = value;
        }
        buffer[1] = cosine[0];
        buffer[n - 1] = -sine[0];
        for m in 1..q {
            let s = sine[q - m];
            let s = if (q - m).is_multiple_of(2) { s } else { -s };
            buffer[4 * m - 1] = cosine[m] - s;
            buffer[4 * m + 1] = cosine[m] + s;
        }
        Ok(())
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "all indices are bounded by N = 4q and the rotations use real samples"
    )]
    fn type3(&self, buffer: &mut [T], scratch: &mut [T]) -> Result<(), TransformError> {
        let n = self.len();
        let h = n / 2;
        let q = n / 4;
        let (data, extra) = scratch.split_at_mut(n);
        let (even, odd) = data.split_at_mut(h);
        let (cosine, sine) = odd.split_at_mut(q);

        // Transpose the interleaving. The even path keeps the original
        // DC weight. Double both odd endpoints because the smaller
        // DCT-III plans will each halve their own first coefficient.
        for (out, &value) in even.iter_mut().zip(buffer.iter().step_by(2)) {
            *out = value;
        }
        cosine[0] = buffer[1] * T::two();
        sine[0] = buffer[n - 1] * T::two();
        for m in 1..q {
            cosine[m] = buffer[4 * m - 1] + buffer[4 * m + 1];
            sine[q - m] = buffer[4 * m - 1] - buffer[4 * m + 1];
        }

        // These transforms serve the same three branches in reverse.
        let work = if extra.is_empty() {
            &mut *buffer
        } else {
            extra
        };
        self.half.process_dct3_with_scratch(even, work)?;
        self.quarter.process_dct3_with_scratch(cosine, work)?;
        self.quarter.process_dct3_with_scratch(sine, work)?;

        // Undo the sine modulation, rotate by theta_j, and combine
        // each odd contribution with both reflected copies of the even one.
        for (j, &w) in self.twiddles.iter().enumerate() {
            let s = if j % 2 == 0 { sine[j] } else { -sine[j] };
            let x = cosine[j] * w.re + s * w.im;
            let y = cosine[j] * w.im - s * w.re;
            buffer[j] = even[j] + x;
            buffer[n - 1 - j] = even[j] - x;
            buffer[h - 1 - j] = even[h - 1 - j] + y;
            buffer[h + j] = even[h - 1 - j] - y;
        }
        Ok(())
    }
}

impl<T: DctNum> Dct2<T> for Type2And3SplitRadix<T> {
    fn process_dct2_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        self.type2(buffer, scratch)
    }
}

impl<T: DctNum> Dst2<T> for Type2And3SplitRadix<T> {
    fn process_dst2_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        negate_odd(buffer);
        self.type2(buffer, scratch)?;
        buffer.reverse();
        Ok(())
    }
}

impl<T: DctNum> Dct3<T> for Type2And3SplitRadix<T> {
    fn process_dct3_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        self.type3(buffer, scratch)
    }
}

impl<T: DctNum> Dst3<T> for Type2And3SplitRadix<T> {
    fn process_dst3_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        buffer.reverse();
        self.type3(buffer, scratch)?;
        negate_odd(buffer);
        Ok(())
    }
}

impl<T: DctNum> TransformType2And3<T> for Type2And3SplitRadix<T> {}

impl<T> Length for Type2And3SplitRadix<T> {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the constructor verifies 16 times the quarter length fits usize"
    )]
    fn len(&self) -> usize {
        self.twiddles.len() * 4
    }
}

impl<T> RequiredScratch for Type2And3SplitRadix<T> {
    fn get_scratch_len(&self) -> usize {
        self.scratch_len
    }
}
