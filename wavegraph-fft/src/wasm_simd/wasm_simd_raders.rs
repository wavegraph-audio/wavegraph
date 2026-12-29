pub(crate) use crate::simd::simd_raders::SimdRaders as WasmSimdRaders;

#[cfg(test)]
mod unit_tests {
    use crate::simd::simd_raders::test_bodies;
    use crate::wasm_simd::wasm_simd_vector::{WasmVector32, WasmVector64};
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::WasmSimdRaders;
    use crate::Fft;
    use crate::simd::simd_vector::SimdVector;
    use alloc::sync::Arc;

    fn new_fn<V: SimdVector + 'static>(
        inner_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
    ) -> Arc<dyn Fft<V::ScalarType> + Send + Sync> {
        Arc::new(WasmSimdRaders::<V, V::ScalarType>::new(inner_fft).expect("valid test plan"))
    }

    #[wasm_bindgen_test]
    fn test_wasm_simd_raders_f64() {
        test_bodies::prime_lengths::<WasmVector64>(&new_fn::<WasmVector64>);
    }

    #[wasm_bindgen_test]
    fn test_wasm_simd_raders_f32() {
        test_bodies::prime_lengths::<WasmVector32>(&new_fn::<WasmVector32>);
    }
}
