pub(crate) use crate::simd::simd_radixn::SimdRadixN as FcmaRadixN;

#[cfg(test)]
mod unit_tests {
    use super::super::fcma_vector::{FcmaVector32, FcmaVector64};
    use crate::Fft;
    use crate::common::RadixFactor;
    use crate::simd::simd_radixn::test_bodies;

    use super::FcmaRadixN;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        factors: &[RadixFactor],
        base_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(FcmaRadixN::<V, V::ScalarType>::new(factors, base_fft))
    }

    #[test]
    fn test_fcma_radixn_f64() {
        if !crate::cpu::fcma() {
            return;
        }
        // f64 fits one complex per vector, so every base length is legal
        test_bodies::factor_pairs::<FcmaVector64>(&[1, 2, 3, 4, 5, 6], &new_fn::<FcmaVector64>);
    }

    #[test]
    fn test_fcma_radixn_f32() {
        if !crate::cpu::fcma() {
            return;
        }
        // f32 fits two complex per vector, so an odd base length means every layer ends with a
        // partial column
        test_bodies::factor_pairs::<FcmaVector32>(&[1, 2, 3, 4, 5, 6], &new_fn::<FcmaVector32>);
    }

    #[test]
    fn test_fcma_radixn_composite_base() {
        if !crate::cpu::fcma() {
            return;
        }
        test_bodies::composite_base::<FcmaVector32, FcmaVector64>(
            &new_fn::<FcmaVector32>,
            &new_fn::<FcmaVector64>,
        );
    }

    #[test]
    fn test_fcma_radixn_large_recipes() {
        if !crate::cpu::fcma() {
            return;
        }
        test_bodies::large_recipes::<FcmaVector32, FcmaVector64>(
            &new_fn::<FcmaVector32>,
            &new_fn::<FcmaVector64>,
        );
    }

    #[test]
    #[ignore]
    fn test_fcma_radixn_six_layers() {
        test_bodies::six_layers::<FcmaVector32, FcmaVector64>(
            &new_fn::<FcmaVector32>,
            &new_fn::<FcmaVector64>,
        );
    }
}
