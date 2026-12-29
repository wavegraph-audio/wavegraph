pub(crate) use crate::simd::simd_bluesteins::SimdBluesteins as NeonBluesteins;

#[cfg(test)]
mod unit_tests {
    use crate::simd::simd_bluesteins::test_bodies;
    use core::arch::aarch64::{float32x4_t, float64x2_t};

    use super::NeonBluesteins;
    use crate::Fft;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        len: usize,
        inner_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(NeonBluesteins::<V, V::ScalarType>::new(len, inner_fft).expect("valid test plan"))
    }

    #[test]
    fn test_neon_bluesteins_f64() {
        if !crate::cpu::neon() {
            return;
        }
        test_bodies::inner_lengths::<float64x2_t>(&new_fn::<float64x2_t>);
    }

    #[test]
    fn test_neon_bluesteins_f32() {
        if !crate::cpu::neon() {
            return;
        }
        // f32 fits two complex per vector, so an odd length means the multiply loops end with a
        // partial load and store
        test_bodies::inner_lengths::<float32x4_t>(&new_fn::<float32x4_t>);
    }
}
