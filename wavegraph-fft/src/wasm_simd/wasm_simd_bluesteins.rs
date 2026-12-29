pub(crate) use crate::simd::simd_bluesteins::SimdBluesteins as WasmSimdBluesteins;

#[cfg(test)]
mod unit_tests {
    use crate::simd::simd_bluesteins::test_bodies;
    use crate::wasm_simd::wasm_simd_vector::{WasmVector32, WasmVector64};
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::WasmSimdBluesteins;
    use crate::Fft;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        len: usize,
        inner_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(
            WasmSimdBluesteins::<V, V::ScalarType>::new(len, inner_fft).expect("valid test plan"),
        )
    }

    #[wasm_bindgen_test]
    fn test_wasm_simd_bluesteins_f64() {
        test_bodies::inner_lengths::<WasmVector64>(&new_fn::<WasmVector64>);
    }

    #[wasm_bindgen_test]
    fn test_wasm_simd_bluesteins_f32() {
        // f32 fits two complex per vector, so an odd length means the multiply loops end with a
        // partial load and store
        test_bodies::inner_lengths::<WasmVector32>(&new_fn::<WasmVector32>);
    }
}
