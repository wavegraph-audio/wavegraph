//! Even type-IV transforms via half-length type-III transforms.

use alloc::{boxed::Box, sync::Arc};
use core::fmt;
use num_complex::Complex;

use crate::dct::{
    Dct4, DctNum, Dst4, RequiredScratch, TransformType2And3, TransformType4, checked_scratch,
    twiddles,
};
use crate::{Length, TransformError};

/// DCT-IV and DST-IV via one DCT-III and one DST-III of half the length.
pub struct Type4ConvertToType3Even<T> {
    inner: Arc<dyn TransformType2And3<T> + Send + Sync>,
    twiddles: Box<[Complex<T>]>,
    scratch_len: usize,
}

impl<T> fmt::Debug for Type4ConvertToType3Even<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Type4ConvertToType3Even")
            .field("len", &self.len())
            .field("scratch_len", &self.scratch_len)
            .finish_non_exhaustive()
    }
}

/// The outer plan writes N real values before running any inner transform.
/// Reuse the original block unless the largest inner plan needs more space.
pub(super) fn recursive_scratch_len<T>(n: usize, largest: usize) -> Result<usize, TransformError> {
    let extra = if largest <= n { 0 } else { largest };
    crate::dct::storage::<T>(n.checked_add(extra).ok_or(TransformError::SizeOverflow)?)
}

impl<T: DctNum> Type4ConvertToType3Even<T> {
    /// Builds a plan of length `2 * inner.len()`.
    ///
    /// # Errors
    ///
    /// Returns an error if the inner plan is empty, or the length calculations
    /// exceed the target's address space.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the checked period bounds every twiddle index and block length"
    )]
    pub fn new(
        inner: Arc<dyn TransformType2And3<T> + Send + Sync>,
    ) -> Result<Self, TransformError> {
        let half = inner.len();
        if half == 0 {
            return Err(TransformError::InvalidLength);
        }
        let period = crate::dct::period(half, 16)?;
        let scratch_len = recursive_scratch_len::<T>(half * 2, inner.get_scratch_len())?;

        // With N = 2 * half, the phase between an input pair and its
        // midpoint is pi (k+1/2)/(2N) = 2 pi (2k+1)/(8N).
        let twiddles = (0..half)
            .map(|k| twiddles::single_twiddle(2 * k + 1, period).conj())
            .collect();
        Ok(Self {
            inner,
            twiddles,
            scratch_len,
        })
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "even nonzero length bounds the pair indices and rotations are floating point"
    )]
    fn transform<const SINE: bool>(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        let n = self.len();
        let half = n / 2;
        let (data, extra) = scratch.split_at_mut(n);
        let (cosine, sine) = data.split_at_mut(half);

        // Let theta = pi (k+1/2)/N. Inputs 2j-1 and 2j have phases
        // 2j theta +/- theta/2. Expand about their midpoint 2j theta.
        // The sum multiplies cos(theta/2), the difference sin(theta/2).
        // Double the unpaired endpoints to cancel the type-III half weights.
        cosine[0] = buffer[0] * T::two();
        sine[half - 1] = buffer[n - 1] * T::two();
        for j in 1..half {
            let a = buffer[2 * j - 1];
            let b = buffer[2 * j];
            if SINE {
                sine[j - 1] = a + b;
                cosine[j] = b - a;
            } else {
                cosine[j] = a + b;
                sine[j - 1] = a - b;
            }
        }

        // The midpoint grid spans the DCT-III and DST-III of length
        // N/2. Both transforms can reuse the same workspace in sequence.
        let work = if extra.is_empty() {
            &mut *buffer
        } else {
            extra
        };
        self.inner.process_dct3_with_scratch(cosine, work)?;
        self.inner.process_dst3_with_scratch(sine, work)?;

        // At the reflected bin N-1-k, theta becomes pi-theta. This
        // preserves cos(2j theta) and negates sin(2j theta), while the
        // half-angle cosine and sine exchange places.
        for (k, &w) in self.twiddles.iter().enumerate() {
            let (a, b) = if SINE {
                (sine[k], cosine[k])
            } else {
                (cosine[k], sine[k])
            };
            buffer[k] = a * w.re + b * w.im;
            let reflected = a * w.im - b * w.re;
            buffer[n - 1 - k] = if SINE { -reflected } else { reflected };
        }
        Ok(())
    }
}

impl<T: DctNum> Dct4<T> for Type4ConvertToType3Even<T> {
    fn process_dct4_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        self.transform::<false>(buffer, scratch)
    }
}

impl<T: DctNum> Dst4<T> for Type4ConvertToType3Even<T> {
    fn process_dst4_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        self.transform::<true>(buffer, scratch)
    }
}

impl<T: DctNum> TransformType4<T> for Type4ConvertToType3Even<T> {}

impl<T> Length for Type4ConvertToType3Even<T> {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the constructor verifies 16 times the inner length fits usize"
    )]
    fn len(&self) -> usize {
        self.twiddles.len() * 2
    }
}

impl<T> RequiredScratch for Type4ConvertToType3Even<T> {
    fn get_scratch_len(&self) -> usize {
        self.scratch_len
    }
}
