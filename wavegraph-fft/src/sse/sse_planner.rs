use super::{
    sse_bluesteins::SseBluesteins, sse_butterflies::*, sse_prime_butterflies,
    sse_raders::SseRaders, sse_radix4::SseRadix4, sse_radixn::SseRadixN,
};
use crate::simd::planner::simd_planner;
use core::arch::x86_64::{__m128, __m128d};

simd_planner! {
    /// Selects a mix of scalar and SSE algorithms for the requested FFT length.
    ///
    /// Enable the `sse` feature of `wavegraph-fft` and use an x86-64 CPU with SSE4.1.
    ///
    /// ~~~
    /// // One plan serves all blocks of the same length.
    /// use wavegraph_fft::{FftPlannerSse, num_complex::Complex};
    ///
    /// if let Ok(mut planner) = FftPlannerSse::new() {
    ///     let fft = planner.plan_fft_forward(1024).expect("valid transform dimensions");
    ///     let mut block = vec![Complex::<f32>::default(); fft.len()];
    ///     fft.process(&mut block).expect("valid transform dimensions");
    /// }
    /// ~~~
    ///
    /// Reuse the same planner to share cached data across transforms. Each plan
    /// owns its data through an [`Arc`](alloc::sync::Arc), so it remains valid after you drop the planner.
    FftPlannerSse, crate::cpu::sse41(),
    vectors: __m128, __m128d,
    stages: SseRadix4, SseRadixN, SseRaders, SseBluesteins,
    primes: sse_prime_butterflies,
    butterflies: {
        1 => (SseF32Butterfly1, SseF64Butterfly1),
        2 => (SseF32Butterfly2, SseF64Butterfly2),
        3 => (SseF32Butterfly3, SseF64Butterfly3),
        4 => (SseF32Butterfly4, SseF64Butterfly4),
        5 => (SseF32Butterfly5, SseF64Butterfly5),
        6 => (SseF32Butterfly6, SseF64Butterfly6),
        8 => (SseF32Butterfly8, SseF64Butterfly8),
        9 => (SseF32Butterfly9, SseF64Butterfly9),
        10 => (SseF32Butterfly10, SseF64Butterfly10),
        12 => (SseF32Butterfly12, SseF64Butterfly12),
        15 => (SseF32Butterfly15, SseF64Butterfly15),
        16 => (SseF32Butterfly16, SseF64Butterfly16),
        24 => (SseF32Butterfly24, SseF64Butterfly24),
        32 => (SseF32Butterfly32, SseF64Butterfly32),
    }
}
