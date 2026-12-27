use alloc::sync::Arc;

use num_complex::Complex;

use crate::{
    Fft, FftDirection, FftNum,
    algorithm::butterflies::{
        Butterfly1, Butterfly2, Butterfly4, Butterfly8, Butterfly16, Butterfly32,
    },
    simd::simd_radix4::SimdRadix4,
};

/// FFT algorithm optimized for power-of-two sizes
///
/// ~~~
/// // Computes a forward FFT of size 4096
/// use wavegraph_fft::algorithm::Radix4;
/// use wavegraph_fft::{Fft, FftDirection};
/// use wavegraph_fft::num_complex::Complex;
///
/// let mut buffer = vec![Complex{ re: 0.0f32, im: 0.0f32 }; 4096];
///
/// let fft = Radix4::new(4096, FftDirection::Forward).expect("valid plan");
/// fft.process(&mut buffer).expect("valid transform dimensions");
/// ~~~
pub struct Radix4<T: FftNum>(SimdRadix4<Complex<T>, T>);
impl<T: FftNum> Radix4<T> {
    /// Plans a power-of-two transform.
    ///
    /// # Errors
    ///
    /// Returns an error if `len` is not a power of two.
    pub fn new(len: usize, direction: FftDirection) -> Result<Self, crate::TransformError> {
        if !len.is_power_of_two() {
            return Err(crate::TransformError::InvalidLength);
        }

        // figure out which base length we're going to use
        let exponent = len.trailing_zeros();
        let (base_exponent, base_fft): (u32, Arc<dyn Fft<T> + Send + Sync>) = match exponent {
            0 => (0, Arc::new(Butterfly1::new(direction))),
            1 => (1, Arc::new(Butterfly2::new(direction))),
            2 => (2, Arc::new(Butterfly4::new(direction))),
            3 => (3, Arc::new(Butterfly8::new(direction))),
            _ => {
                if exponent % 2 == 1 {
                    (5, Arc::new(Butterfly32::new(direction)))
                } else {
                    (4, Arc::new(Butterfly16::new(direction)))
                }
            }
        };

        // Each remaining radix-4 stage contributes two factors of two.
        let remaining = exponent
            .checked_sub(base_exponent)
            .ok_or(crate::TransformError::InvalidLength)?;
        Self::new_with_base(remaining / 2, base_fft)
    }

    /// Constructs a Radix4 instance which computes FFTs of length `4^k * base_fft.len()`
    ///
    /// # Errors
    /// Returns an error if a nonempty set of radix-4 stages has a zero-length base,
    /// or the transform length or scratch requirement overflows `usize`.
    pub fn new_with_base(
        k: u32,
        base_fft: Arc<dyn Fft<T> + Send + Sync>,
    ) -> Result<Self, crate::TransformError> {
        let base_len = base_fft.len();
        if k != 0 && base_len == 0 {
            return Err(crate::TransformError::InvalidLength);
        }
        let len = 4usize
            .checked_pow(k)
            .and_then(|factor| factor.checked_mul(base_len))
            .ok_or(crate::TransformError::SizeOverflow)?;
        crate::plan::check_len::<T>(len)?;
        let work = len
            .checked_add(base_fft.get_outofplace_scratch_len())
            .ok_or(crate::TransformError::SizeOverflow)?;
        core::alloc::Layout::array::<Complex<T>>(work.max(base_fft.get_inplace_scratch_len()))
            .map_err(|_| crate::TransformError::SizeOverflow)?;
        Ok(Self(SimdRadix4::new(k, base_fft)))
    }
}
boilerplate_scalar_fft!(Radix4, #[inline(always)]);

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;

    use num_complex::Complex;

    use crate::{
        Fft, FftDirection, FftNum,
        algorithm::Radix4,
        simd::simd_radix4::test_bodies,
        test_utils::{check_fft_algorithm, construct_base},
    };

    fn new_fn<T: FftNum>(
        k: u32,
        base_fft: Arc<dyn Fft<T> + Send + Sync>,
    ) -> Arc<dyn Fft<T> + Send + Sync> {
        Arc::new(Radix4::new_with_base(k, base_fft).expect("valid transform"))
    }

    #[test]
    fn test_scalar_radix4_f64() {
        // a scalar vector is a single complex number, so every base length is legal
        test_bodies::factor_pairs::<Complex<f64>>(&[1, 2, 3, 4, 5, 6], &new_fn);
    }

    #[test]
    fn test_scalar_radix4_f32() {
        // the scalar vector is one complex number whatever the precision, so f32 is no different
        test_bodies::factor_pairs::<Complex<f32>>(&[1, 2, 3, 4, 5, 6], &new_fn);
    }

    #[test]
    fn test_scalar_radix4_composite_base() {
        test_bodies::composite_base::<Complex<f32>, Complex<f64>>(&new_fn, &new_fn);
    }

    // The above tests get coverage of SimdRadixN itself - but since we're a newtype with wrapper functions etc, we also want coverage on the wrapper code
    #[test]
    fn test_scalar_radix4_with_length() {
        for pow in 0..8 {
            let len = 1 << pow;

            let forward_fft =
                Radix4::new(len, FftDirection::Forward).expect("valid transform dimensions");
            check_fft_algorithm::<f32>(&forward_fft, len, FftDirection::Forward);

            let inverse_fft =
                Radix4::new(len, FftDirection::Inverse).expect("valid transform dimensions");
            check_fft_algorithm::<f32>(&inverse_fft, len, FftDirection::Inverse);
        }
    }

    #[test]
    fn test_scalar_radix4_with_base() {
        for base in 1..=9 {
            let base_forward = construct_base(base, FftDirection::Forward);
            let base_inverse = construct_base(base, FftDirection::Inverse);

            for k in 0..4 {
                test_radix4(k, Arc::clone(&base_forward));
                test_radix4(k, Arc::clone(&base_inverse));
            }
        }
    }

    fn test_radix4(k: u32, base_fft: Arc<dyn Fft<f64> + Send + Sync>) {
        let len = base_fft
            .len()
            .checked_mul(4usize.pow(k))
            .expect("small test FFT");
        let direction = base_fft.fft_direction();
        let fft = Radix4::new_with_base(k, base_fft).expect("valid transform");

        check_fft_algorithm::<f64>(&fft, len, direction);
    }
}
