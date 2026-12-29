pub(crate) use crate::simd::simd_bluesteins::SimdBluesteins as SseBluesteins;

#[cfg(test)]
mod unit_tests {
    use crate::simd::simd_bluesteins::test_bodies;
    use core::arch::x86_64::{__m128, __m128d};

    use super::SseBluesteins;
    use crate::Fft;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        len: usize,
        inner_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(SseBluesteins::<V, V::ScalarType>::new(len, inner_fft).expect("valid test plan"))
    }

    #[test]
    fn test_sse_bluesteins_f64() {
        if !crate::cpu::sse41() {
            return;
        }
        test_bodies::inner_lengths::<__m128d>(&new_fn::<__m128d>);
    }

    #[test]
    fn test_sse_bluesteins_f32() {
        if !crate::cpu::sse41() {
            return;
        }
        // f32 fits two complex per vector, so an odd length means the multiply loops end with a
        // partial load and store
        test_bodies::inner_lengths::<__m128>(&new_fn::<__m128>);
    }
}
