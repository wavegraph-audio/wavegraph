pub(crate) use crate::simd::simd_raders::SimdRaders as FcmaRaders;

#[cfg(test)]
mod unit_tests {
    use super::super::fcma_vector::{FcmaVector32, FcmaVector64};
    use crate::simd::simd_raders::test_bodies;

    use super::FcmaRaders;
    use crate::Fft;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        inner_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(FcmaRaders::<V, V::ScalarType>::new(inner_fft).expect("valid test plan"))
    }

    #[test]
    fn test_fcma_raders_f64() {
        if !crate::cpu::fcma() {
            return;
        }
        test_bodies::prime_lengths::<FcmaVector64>(&new_fn::<FcmaVector64>);
    }

    #[test]
    fn test_fcma_raders_f32() {
        if !crate::cpu::fcma() {
            return;
        }
        test_bodies::prime_lengths::<FcmaVector32>(&new_fn::<FcmaVector32>);
    }
}
