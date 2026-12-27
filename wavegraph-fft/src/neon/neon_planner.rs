use super::{
    neon_bluesteins::NeonBluesteins, neon_butterflies::*, neon_prime_butterflies,
    neon_raders::NeonRaders, neon_radix4::NeonRadix4, neon_radixn::NeonRadixN,
};
use crate::simd::planner::simd_planner;
use core::arch::aarch64::{float32x4_t, float64x2_t};

simd_planner! {
    /// Selects a mix of scalar and Neon algorithms for the requested FFT length.
    ///
    /// Enable the `neon` feature of `wavegraph-fft` on AArch64.
    ///
    /// ~~~
    /// // One plan serves all blocks of the same length.
    /// use wavegraph_fft::{FftPlannerNeon, num_complex::Complex};
    ///
    /// if let Ok(mut planner) = FftPlannerNeon::new() {
    ///     let fft = planner.plan_fft_forward(1024).expect("valid transform dimensions");
    ///     let mut block = vec![Complex::<f32>::default(); fft.len()];
    ///     fft.process(&mut block).expect("valid transform dimensions");
    /// }
    /// ~~~
    ///
    /// Reuse the same planner to share cached data across transforms. Each plan
    /// owns its data through an [`Arc`](alloc::sync::Arc), so it remains valid after you drop the planner.
    FftPlannerNeon, crate::cpu::neon(),
    vectors: float32x4_t, float64x2_t,
    stages: NeonRadix4, NeonRadixN, NeonRaders, NeonBluesteins,
    primes: neon_prime_butterflies,
    butterflies: {
        1 => (NeonF32Butterfly1, NeonF64Butterfly1),
        2 => (NeonF32Butterfly2, NeonF64Butterfly2),
        3 => (NeonF32Butterfly3, NeonF64Butterfly3),
        4 => (NeonF32Butterfly4, NeonF64Butterfly4),
        5 => (NeonF32Butterfly5, NeonF64Butterfly5),
        6 => (NeonF32Butterfly6, NeonF64Butterfly6),
        8 => (NeonF32Butterfly8, NeonF64Butterfly8),
        9 => (NeonF32Butterfly9, NeonF64Butterfly9),
        10 => (NeonF32Butterfly10, NeonF64Butterfly10),
        12 => (NeonF32Butterfly12, NeonF64Butterfly12),
        15 => (NeonF32Butterfly15, NeonF64Butterfly15),
        16 => (NeonF32Butterfly16, NeonF64Butterfly16),
        24 => (NeonF32Butterfly24, NeonF64Butterfly24),
        32 => (NeonF32Butterfly32, NeonF64Butterfly32),
    }
}
