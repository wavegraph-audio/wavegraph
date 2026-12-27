use super::wasm_simd_vector::{WasmVector32, WasmVector64};
use super::{
    wasm_simd_bluesteins::WasmSimdBluesteins, wasm_simd_butterflies::*,
    wasm_simd_prime_butterflies, wasm_simd_raders::WasmSimdRaders,
    wasm_simd_radix4::WasmSimdRadix4, wasm_simd_radixn::WasmSimdRadixN,
};
use crate::simd::planner::simd_planner;

simd_planner! {
    /// Selects a mix of scalar and WebAssembly SIMD algorithms for the requested FFT length.
    ///
    /// Enable the `wasm_simd` feature of `wavegraph-fft` on wasm32 and use a runtime
    /// that supports [fixed-width SIMD](https://webassembly.org/roadmap/).
    ///
    /// ~~~
    /// // One plan serves all blocks of the same length.
    /// use wavegraph_fft::{FftPlannerWasmSimd, num_complex::Complex};
    ///
    /// if let Ok(mut planner) = FftPlannerWasmSimd::new() {
    ///     let fft = planner.plan_fft_forward(1024).expect("valid transform dimensions");
    ///     let mut block = vec![Complex::<f32>::default(); fft.len()];
    ///     fft.process(&mut block).expect("valid transform dimensions");
    /// }
    /// ~~~
    ///
    /// Reuse the same planner to share cached data across transforms. Each plan
    /// owns its data through an [`Arc`](alloc::sync::Arc), so it remains valid after you drop the planner.
    FftPlannerWasmSimd, true,
    vectors: WasmVector32, WasmVector64,
    stages: WasmSimdRadix4, WasmSimdRadixN, WasmSimdRaders, WasmSimdBluesteins,
    primes: wasm_simd_prime_butterflies,
    butterflies: {
        1 => (WasmSimdF32Butterfly1, WasmSimdF64Butterfly1),
        2 => (WasmSimdF32Butterfly2, WasmSimdF64Butterfly2),
        3 => (WasmSimdF32Butterfly3, WasmSimdF64Butterfly3),
        4 => (WasmSimdF32Butterfly4, WasmSimdF64Butterfly4),
        5 => (WasmSimdF32Butterfly5, WasmSimdF64Butterfly5),
        6 => (WasmSimdF32Butterfly6, WasmSimdF64Butterfly6),
        8 => (WasmSimdF32Butterfly8, WasmSimdF64Butterfly8),
        9 => (WasmSimdF32Butterfly9, WasmSimdF64Butterfly9),
        10 => (WasmSimdF32Butterfly10, WasmSimdF64Butterfly10),
        12 => (WasmSimdF32Butterfly12, WasmSimdF64Butterfly12),
        15 => (WasmSimdF32Butterfly15, WasmSimdF64Butterfly15),
        16 => (WasmSimdF32Butterfly16, WasmSimdF64Butterfly16),
        24 => (WasmSimdF32Butterfly24, WasmSimdF64Butterfly24),
        32 => (WasmSimdF32Butterfly32, WasmSimdF64Butterfly32),
    }
}
