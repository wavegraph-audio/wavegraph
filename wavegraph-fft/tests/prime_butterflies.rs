//! Exercise each SIMD planner directly, including SSE on hosts that prefer AVX.

#![cfg(feature = "alloc")]
#![forbid(unsafe_code)]

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{
    Fft, FftDirection, FftNum, FftPlannerFcma, FftPlannerNeon, FftPlannerSse, FftPlannerWasmSimd,
    algorithm::Dft, num_complex::Complex, num_traits::Float,
};

#[allow(
    clippy::arithmetic_side_effects,
    reason = "The test uses odd lengths from 7 to 343 and floating-point samples."
)]
fn check_batches<T: FftNum + Float>(plan: &dyn Fft<T>, n: usize, direction: FftDirection) {
    // Mirrored impulses have opposite phase slopes. The first two pairs
    // expose swaps between f32 lanes, and the fifth block takes the odd tail.
    let delays = [1, n - 1, n / 2, n.div_ceil(2), 0];
    let mut input = vec![
        Complex::new(T::zero(), T::zero());
        n.checked_mul(delays.len()).expect("five small blocks")
    ];
    for (i, block) in input.chunks_exact_mut(n).enumerate() {
        block[delays[i]] = Complex::new(T::one(), -T::one());
    }
    let mut expected = input.clone();
    Dft::new(n, direction)
        .expect("valid length")
        .process(&mut expected)
        .expect("complete blocks");

    // Every bin has magnitude sqrt(2). Allow for rounding in the three
    // radix-7 stages, with a separate error bound on each bin.
    let tolerance = T::epsilon() * T::from_u8(64).expect("exact in either precision");
    for blocks in [4, 5] {
        let len = n.checked_mul(blocks).expect("at most five small blocks");
        let mut actual = input[..len].to_vec();
        plan.process(&mut actual).expect("complete blocks");
        for (i, value) in actual.into_iter().enumerate() {
            assert!(
                (value - expected[i]).norm() < tolerance,
                "{direction:?}, n={n}, blocks={blocks}, index={i}, got {value:?}, expected {:?}",
                expected[i]
            );
        }
    }
}

fn check_planners<T: FftNum + Float>() {
    macro_rules! check {
        ($planner:ident) => {
            if let Ok(mut planner) = $planner::<T>::new() {
                // Cover every direct prime kernel, then 7 x 7 in
                // MixedRadixSmall and 7 x 7 x 7 in RadixN.
                for n in [7, 11, 13, 17, 19, 23, 29, 31, 49, 343] {
                    for direction in [FftDirection::Forward, FftDirection::Inverse] {
                        let plan = planner.plan_fft(n, direction).expect("valid length");
                        check_batches(plan.as_ref(), n, direction);
                    }
                }
            }
        };
    }
    check!(FftPlannerSse);
    check!(FftPlannerNeon);
    check!(FftPlannerFcma);
    check!(FftPlannerWasmSimd);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn prime_batches_and_radix_seven() {
    check_planners::<f32>();
    check_planners::<f64>();
}
