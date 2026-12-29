pub(crate) use crate::simd::simd_bluesteins::SimdBluesteins as FcmaBluesteins;

#[cfg(test)]
mod unit_tests {
    use super::super::fcma_vector::{FcmaVector32, FcmaVector64};
    use crate::simd::simd_bluesteins::test_bodies;

    use super::FcmaBluesteins;
    use crate::Fft;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        len: usize,
        inner_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(FcmaBluesteins::<V, V::ScalarType>::new(len, inner_fft).expect("valid test plan"))
    }

    #[test]
    fn test_fcma_bluesteins_f64() {
        if !crate::cpu::fcma() {
            return;
        }
        test_bodies::inner_lengths::<FcmaVector64>(&new_fn::<FcmaVector64>);
    }

    #[test]
    fn test_fcma_bluesteins_f32() {
        if !crate::cpu::fcma() {
            return;
        }
        // f32 fits two complex per vector, so an odd length means the multiply loops end with a
        // partial load and store
        test_bodies::inner_lengths::<FcmaVector32>(&new_fn::<FcmaVector32>);
    }
}
