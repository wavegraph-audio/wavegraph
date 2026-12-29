pub(crate) use crate::simd::simd_radix4::SimdRadix4 as SseRadix4;

#[cfg(test)]
mod unit_tests {
    use crate::simd::simd_radix4::test_bodies;
    use core::arch::x86_64::{__m128, __m128d};

    use super::SseRadix4;
    use crate::Fft;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        k: u32,
        base_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(SseRadix4::<V, V::ScalarType>::new(k, base_fft))
    }

    #[test]
    fn test_sse_radix4_replacement_f64() {
        if !crate::cpu::sse41() {
            return;
        }
        // f64 fits one complex per vector, so every base length is legal
        test_bodies::factor_pairs::<__m128d>(&[1, 2, 3, 4, 5, 6], &new_fn::<__m128d>);
    }

    #[test]
    fn test_sse_radix4_replacement_f32() {
        if !crate::cpu::sse41() {
            return;
        }
        // f32 fits two complex per vector, so an odd base length means every layer ends with a
        // partial column
        test_bodies::factor_pairs::<__m128>(&[1, 2, 3, 4, 5, 6], &new_fn::<__m128>);
    }

    #[test]
    fn test_sse_radix4_replacement_composite_base() {
        if !crate::cpu::sse41() {
            return;
        }
        test_bodies::composite_base::<__m128, __m128d>(&new_fn::<__m128>, &new_fn::<__m128d>);
    }
}
