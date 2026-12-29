pub(crate) use crate::simd::simd_radixn::SimdRadixN as NeonRadixN;

#[cfg(test)]
mod unit_tests {
    use crate::Fft;
    use crate::common::RadixFactor;
    use crate::simd::simd_radixn::test_bodies;
    use core::arch::aarch64::{float32x4_t, float64x2_t};

    use super::NeonRadixN;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        factors: &[RadixFactor],
        base_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(NeonRadixN::<V, V::ScalarType>::new(factors, base_fft))
    }

    #[test]
    fn test_neon_radixn_f64() {
        if !crate::cpu::neon() {
            return;
        }
        // f64 fits one complex per vector, so every base length is legal
        test_bodies::factor_pairs::<float64x2_t>(&[1, 2, 3, 4, 5, 6], &new_fn::<float64x2_t>);
    }

    #[test]
    fn test_neon_radixn_f32() {
        if !crate::cpu::neon() {
            return;
        }
        // f32 fits two complex per vector, so an odd base length means every layer ends with a
        // partial column
        test_bodies::factor_pairs::<float32x4_t>(&[1, 2, 3, 4, 5, 6], &new_fn::<float32x4_t>);
    }

    #[test]
    fn test_neon_radixn_composite_base() {
        if !crate::cpu::neon() {
            return;
        }
        test_bodies::composite_base::<float32x4_t, float64x2_t>(
            &new_fn::<float32x4_t>,
            &new_fn::<float64x2_t>,
        );
    }

    #[test]
    fn test_neon_radixn_large_recipes() {
        if !crate::cpu::neon() {
            return;
        }
        test_bodies::large_recipes::<float32x4_t, float64x2_t>(
            &new_fn::<float32x4_t>,
            &new_fn::<float64x2_t>,
        );
    }

    #[test]
    #[ignore]
    fn test_neon_radixn_six_layers() {
        test_bodies::six_layers::<float32x4_t, float64x2_t>(
            &new_fn::<float32x4_t>,
            &new_fn::<float64x2_t>,
        );
    }
}
