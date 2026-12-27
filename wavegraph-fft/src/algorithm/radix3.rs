use alloc::{sync::Arc, vec::Vec};

use num_complex::Complex;

use crate::Fft;
use crate::algorithm::butterflies::{Butterfly1, Butterfly3, Butterfly9, Butterfly27};
use crate::array_utils::compute_logarithm;
use crate::common::RadixFactor;
use crate::simd::simd_radixn::SimdRadixN;
use crate::{FftDirection, common::FftNum};

/// FFT algorithm optimized for power-of-three sizes
///
/// ~~~
/// // Computes a forward FFT of size 2187
/// use wavegraph_fft::algorithm::Radix3;
/// use wavegraph_fft::{Fft, FftDirection};
/// use wavegraph_fft::num_complex::Complex;
///
/// let mut buffer = vec![Complex{ re: 0.0f32, im: 0.0f32 }; 2187];
///
/// let fft = Radix3::new(2187, FftDirection::Forward).expect("valid plan");
/// fft.process(&mut buffer).expect("valid transform dimensions");
/// ~~~
pub struct Radix3<T: FftNum>(SimdRadixN<Complex<T>, T>);

impl<T: FftNum> Radix3<T> {
    /// Plans a power-of-three transform.
    ///
    /// # Errors
    ///
    /// Returns an error if `len` is not a power of three.
    pub fn new(len: usize, direction: FftDirection) -> Result<Self, crate::TransformError> {
        // Factor the length as 3^exponent before selecting the base butterfly.
        let exponent = compute_logarithm::<3>(len).ok_or(crate::TransformError::InvalidLength)?;
        crate::plan::check_len::<T>(len)?;

        // figure out which base length we're going to use
        let (base_exponent, base_fft): (u32, Arc<dyn Fft<T> + Send + Sync>) = match exponent {
            0 => (0, Arc::new(Butterfly1::new(direction))),
            1 => (1, Arc::new(Butterfly3::new(direction))),
            2 => (2, Arc::new(Butterfly9::new(direction))),
            _ => (3, Arc::new(Butterfly27::new(direction))),
        };

        // Each remaining radix-3 stage contributes one factor of three.
        let remaining = exponent
            .checked_sub(base_exponent)
            .ok_or(crate::TransformError::InvalidLength)?;
        Ok(Self::new_with_base(remaining, base_fft))
    }

    /// Constructs a Radix3 instance which computes FFTs of length `3^k * base_fft.len()`
    fn new_with_base(k: u32, base_fft: Arc<dyn Fft<T> + Send + Sync>) -> Self {
        let factors = core::iter::repeat_n(RadixFactor::Factor3, k as usize).collect::<Vec<_>>();
        Self(SimdRadixN::new(&factors, base_fft))
    }
}
boilerplate_scalar_fft!(Radix3, #[inline(always)]);

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::test_utils::{check_fft_algorithm, construct_base};

    #[test]
    fn test_scalar_radix3_with_length() {
        for pow in 0..5 {
            let len = 3usize.pow(pow);

            let forward_fft =
                Radix3::new(len, FftDirection::Forward).expect("valid transform dimensions");
            check_fft_algorithm::<f32>(&forward_fft, len, FftDirection::Forward);

            let inverse_fft =
                Radix3::new(len, FftDirection::Inverse).expect("valid transform dimensions");
            check_fft_algorithm::<f32>(&inverse_fft, len, FftDirection::Inverse);
        }
    }

    #[test]
    fn test_scalar_radix3_with_base() {
        for base in 1..=9 {
            let base_forward = construct_base(base, FftDirection::Forward);
            let base_inverse = construct_base(base, FftDirection::Inverse);

            for k in 0..4 {
                test_radix3(k, Arc::clone(&base_forward));
                test_radix3(k, Arc::clone(&base_inverse));
            }
        }
    }

    fn test_radix3(k: u32, base_fft: Arc<dyn Fft<f32> + Send + Sync>) {
        let len = base_fft
            .len()
            .checked_mul(3usize.pow(k))
            .expect("small test FFT");
        let direction = base_fft.fft_direction();
        let fft = Radix3::new_with_base(k, base_fft);

        check_fft_algorithm::<f32>(&fft, len, direction);
    }
}
