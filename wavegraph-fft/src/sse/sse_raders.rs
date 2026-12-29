pub(crate) use crate::simd::simd_raders::SimdRaders as SseRaders;

#[cfg(test)]
mod unit_tests {
    use crate::simd::simd_raders::test_bodies;
    use core::arch::x86_64::{__m128, __m128d};

    use super::SseRaders;
    use crate::Fft;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        inner_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(SseRaders::<V, V::ScalarType>::new(inner_fft).expect("valid test plan"))
    }

    #[test]
    fn test_sse_raders_f64() {
        if !crate::cpu::sse41() {
            return;
        }
        test_bodies::prime_lengths::<__m128d>(&new_fn::<__m128d>);
    }

    #[test]
    fn test_sse_raders_f32() {
        if !crate::cpu::sse41() {
            return;
        }
        test_bodies::prime_lengths::<__m128>(&new_fn::<__m128>);
    }
}
