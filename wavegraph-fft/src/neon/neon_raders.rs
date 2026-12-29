pub(crate) use crate::simd::simd_raders::SimdRaders as NeonRaders;

#[cfg(test)]
mod unit_tests {
    use crate::simd::simd_raders::test_bodies;
    use core::arch::aarch64::{float32x4_t, float64x2_t};

    use super::NeonRaders;
    use crate::Fft;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        inner_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(NeonRaders::<V, V::ScalarType>::new(inner_fft).expect("valid test plan"))
    }

    #[test]
    fn test_neon_raders_f64() {
        if !crate::cpu::neon() {
            return;
        }
        test_bodies::prime_lengths::<float64x2_t>(&new_fn::<float64x2_t>);
    }

    #[test]
    fn test_neon_raders_f32() {
        if !crate::cpu::neon() {
            return;
        }
        test_bodies::prime_lengths::<float32x4_t>(&new_fn::<float32x4_t>);
    }
}
