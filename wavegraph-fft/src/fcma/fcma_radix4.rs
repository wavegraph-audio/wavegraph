pub(crate) use crate::simd::simd_radix4::SimdRadix4 as FcmaRadix4;

#[cfg(test)]
mod unit_tests {
    use super::super::fcma_vector::{FcmaVector32, FcmaVector64};
    use crate::simd::simd_radix4::test_bodies;

    use super::FcmaRadix4;
    use crate::Fft;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        k: u32,
        base_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(FcmaRadix4::<V, V::ScalarType>::new(k, base_fft))
    }

    #[test]
    fn test_fcma_radix4_f64() {
        if !crate::cpu::fcma() {
            return;
        }
        // f64 fits one complex per vector, so every base length is legal
        test_bodies::factor_pairs::<FcmaVector64>(&[1, 2, 3, 4, 5, 6], &new_fn::<FcmaVector64>);
    }

    #[test]
    fn test_fcma_radix4_f32() {
        if !crate::cpu::fcma() {
            return;
        }
        // f32 fits two complex per vector, so an odd base length means every layer ends with a
        // partial column
        test_bodies::factor_pairs::<FcmaVector32>(&[1, 2, 3, 4, 5, 6], &new_fn::<FcmaVector32>);
    }

    #[test]
    fn test_fcma_radix4_composite_base() {
        if !crate::cpu::fcma() {
            return;
        }
        test_bodies::composite_base::<FcmaVector32, FcmaVector64>(
            &new_fn::<FcmaVector32>,
            &new_fn::<FcmaVector64>,
        );
    }
}
