pub(crate) use crate::simd::simd_radixn::SimdRadixN as SseRadixN;

#[cfg(test)]
mod unit_tests {
    use crate::{Fft, common::RadixFactor, simd::simd_radixn::test_bodies};
    use core::arch::x86_64::{__m128, __m128d};

    use super::SseRadixN;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        factors: &[RadixFactor],
        base_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(SseRadixN::<V, V::ScalarType>::new(factors, base_fft))
    }

    #[test]
    fn test_sse_radixn_f64() {
        if !crate::cpu::sse41() {
            return;
        }
        // f64 fits one complex per vector, so every base length is legal
        test_bodies::factor_pairs::<__m128d>(&[1, 2, 3, 4, 5, 6], &new_fn::<__m128d>);
    }

    #[test]
    fn test_sse_radixn_f32() {
        if !crate::cpu::sse41() {
            return;
        }
        // f32 fits two complex per vector, so an odd base length means every layer ends with a
        // partial column
        test_bodies::factor_pairs::<__m128>(&[1, 2, 3, 4, 5, 6], &new_fn::<__m128>);
    }

    #[test]
    fn test_sse_radixn_composite_base() {
        if !crate::cpu::sse41() {
            return;
        }
        test_bodies::composite_base::<__m128, __m128d>(&new_fn::<__m128>, &new_fn::<__m128d>);
    }

    #[test]
    fn test_sse_radixn_large_recipes() {
        if !crate::cpu::sse41() {
            return;
        }
        test_bodies::large_recipes::<__m128, __m128d>(&new_fn::<__m128>, &new_fn::<__m128d>);
    }

    #[test]
    #[ignore]
    fn test_sse_radixn_six_layers() {
        test_bodies::six_layers::<__m128, __m128d>(&new_fn::<__m128>, &new_fn::<__m128d>);
    }
}
