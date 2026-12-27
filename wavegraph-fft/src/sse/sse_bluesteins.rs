//! The SSE side of `SimdBluesteins`.
//!
//! The algorithm itself lives in `src/simd/simd_bluesteins.rs`, shared by every SIMD backend, and
//! the `SimdVector` impls it runs on are in `sse_vector.rs`. All that is left here is the wrapper
//! type and tests.

use alloc::sync::Arc;

use crate::{
    Fft, FftNum,
    simd::{simd_bluesteins::SimdBluesteins, simd_vector::SimdVector},
};

pub struct SseBluesteins<V: SimdVector, T: FftNum>(SimdBluesteins<V, T>);

impl<V: SimdVector, T: FftNum> SseBluesteins<V, T> {
    pub fn new(
        len: usize,
        inner_fft: Arc<dyn Fft<T> + Send + Sync>,
    ) -> Result<Self, crate::TransformError> {
        SimdBluesteins::new(len, inner_fft).map(Self)
    }
}
boilerplate_simd_fft!(SseBluesteins, #[target_feature(enable = "sse4.1")]);

#[cfg(test)]
mod unit_tests {
    use crate::simd::simd_bluesteins::test_bodies;
    use core::arch::x86_64::{__m128, __m128d};

    use super::*;

    fn new_fn<V: SimdVector + 'static>(
        len: usize,
        inner_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(SseBluesteins::<V, V::ScalarType>::new(len, inner_fft).expect("valid test plan"))
    }

    #[test]
    fn test_sse_bluesteins_f64() {
        test_bodies::inner_lengths::<__m128d>(&new_fn::<__m128d>);
    }

    #[test]
    fn test_sse_bluesteins_f32() {
        // f32 fits two complex per vector, so an odd length means the multiply loops end with a
        // partial load and store
        test_bodies::inner_lengths::<__m128>(&new_fn::<__m128>);
    }
}
