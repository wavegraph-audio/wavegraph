use super::fcma_vector::{FcmaVector32, FcmaVector64};
use super::{
    fcma_bluesteins::FcmaBluesteins, fcma_butterflies::*, fcma_prime_butterflies,
    fcma_raders::FcmaRaders, fcma_radix4::FcmaRadix4, fcma_radixn::FcmaRadixN,
};
use crate::simd::planner::simd_planner;

simd_planner! {
    /// Selects a mix of scalar, Neon, and FCMA algorithms for the requested FFT length.
    ///
    /// Enable the `fcma` feature on Rust 1.102 or later and an AArch64 CPU with the
    /// complex multiply-accumulate instructions introduced in ARMv8.3-A.
    ///
    /// ~~~
    /// // One plan serves all blocks of the same length.
    /// use wavegraph_fft::{FftPlannerFcma, num_complex::Complex};
    ///
    /// if let Ok(mut planner) = FftPlannerFcma::new() {
    ///     let fft = planner.plan_fft_forward(1024).expect("valid transform dimensions");
    ///     let mut block = vec![Complex::<f32>::default(); fft.len()];
    ///     fft.process(&mut block).expect("valid transform dimensions");
    /// }
    /// ~~~
    ///
    /// Reuse the same planner to share cached data across transforms. Each plan
    /// owns its data through an [`Arc`](alloc::sync::Arc), so it remains valid after you drop the planner.
    FftPlannerFcma, crate::cpu::fcma(),
    vectors: FcmaVector32, FcmaVector64,
    stages: FcmaRadix4, FcmaRadixN, FcmaRaders, FcmaBluesteins,
    primes: fcma_prime_butterflies,
    butterflies: {
        1 => (FcmaF32Butterfly1, FcmaF64Butterfly1),
        2 => (FcmaF32Butterfly2, FcmaF64Butterfly2),
        3 => (FcmaF32Butterfly3, FcmaF64Butterfly3),
        4 => (FcmaF32Butterfly4, FcmaF64Butterfly4),
        5 => (FcmaF32Butterfly5, FcmaF64Butterfly5),
        6 => (FcmaF32Butterfly6, FcmaF64Butterfly6),
        8 => (FcmaF32Butterfly8, FcmaF64Butterfly8),
        9 => (FcmaF32Butterfly9, FcmaF64Butterfly9),
        10 => (FcmaF32Butterfly10, FcmaF64Butterfly10),
        12 => (FcmaF32Butterfly12, FcmaF64Butterfly12),
        15 => (FcmaF32Butterfly15, FcmaF64Butterfly15),
        16 => (FcmaF32Butterfly16, FcmaF64Butterfly16),
        24 => (FcmaF32Butterfly24, FcmaF64Butterfly24),
        32 => (FcmaF32Butterfly32, FcmaF64Butterfly32),
    }
}
