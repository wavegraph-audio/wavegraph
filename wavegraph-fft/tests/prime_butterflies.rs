//! Exercise fixed kernels without a planner, and each SIMD planner directly.

#![forbid(unsafe_code)]

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{
    Fft, FftDirection, FftNum, algorithm::butterflies::*, num_complex::Complex, num_traits::Float,
};
#[cfg(feature = "alloc")]
use wavegraph_fft::{
    FftPlannerFcma, FftPlannerNeon, FftPlannerSse, FftPlannerWasmSimd, algorithm::Dft,
};

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Two blocks of at most 31 samples, with bounded floating-point inputs."
)]
fn check_fixed<T: FftNum + Float>(plan: &dyn Fft<T>) {
    let n = plan.len();
    let direction = plan.fft_direction();
    let sign = match direction {
        FftDirection::Forward => -1.0,
        FftDirection::Inverse => 1.0,
    };
    // Both components are exact in either precision. Different blocks
    // reveal reads or writes that accidentally cross a block boundary.
    let number = |i: usize| f64::from(u32::try_from(i).expect("two short blocks"));
    let input: Vec<_> = (0..2 * n)
        .map(|i| {
            Complex::new(
                T::from_f64(number(i % 13) / 8.0 - 0.75).expect("bounded sample"),
                T::from_f64(number(i % 9) / 4.0 - 1.0).expect("bounded sample"),
            )
        })
        .collect();
    let mut separate = vec![Complex::new(T::zero(), T::zero()); input.len()];
    plan.process_immutable_with_scratch(&input, &mut separate, &mut [])
        .expect("two complete blocks");
    let mut in_place = input.clone();
    plan.process_with_scratch(&mut in_place, &mut [])
        .expect("two complete blocks");
    assert_eq!(in_place, separate);
    let mut writable = input.clone();
    let mut out = vec![Complex::new(T::zero(), T::zero()); input.len()];
    plan.process_outofplace_with_scratch(&mut writable, &mut out, &mut [])
        .expect("two complete blocks");
    assert_eq!(out, separate);

    // Evaluate the defining sum directly in f64, without pairing samples
    // or using the library's root table. Reduce the phase to one turn.
    let widen =
        |x: &Complex<T>| Complex::new(x.re.to_f64().expect("float"), x.im.to_f64().expect("float"));
    let angle = sign * core::f64::consts::TAU / number(n);
    let tolerance = 32.0 * number(n) * T::epsilon().to_f64().expect("float");
    for (i, value) in separate.iter().enumerate() {
        let start = i / n * n;
        let k = i % n;
        let mut expected = Complex::new(0.0, 0.0);
        for (j, x) in input[start..start + n].iter().enumerate() {
            let (sin, cos) = (angle * number(k * j % n)).sin_cos();
            expected += widen(x) * Complex::new(cos, sin);
        }
        let actual = widen(value);
        assert!(
            (actual - expected).norm() < tolerance,
            "{direction:?}, n={n}, index={i}, got {actual:?}, expected {expected:?}"
        );
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn fixed_primes_without_scratch() {
    macro_rules! check {
        ($($kernel:ident),+) => {
            for direction in [FftDirection::Forward, FftDirection::Inverse] {
                $(
                    check_fixed(&$kernel::<f32>::new(direction));
                    check_fixed(&$kernel::<f64>::new(direction));
                )+
            }
        };
    }
    check!(
        Butterfly5,
        Butterfly7,
        Butterfly11,
        Butterfly13,
        Butterfly17,
        Butterfly19,
        Butterfly23,
        Butterfly29,
        Butterfly31
    );
}

#[cfg(feature = "alloc")]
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

#[cfg(feature = "alloc")]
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

#[cfg(feature = "alloc")]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn prime_batches_and_radix_seven() {
    check_planners::<f32>();
    check_planners::<f64>();
}
