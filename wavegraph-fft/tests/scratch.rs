//! Reuse forward and inverse plans for consecutive complex audio blocks.
//! A delayed impulse checks the forward phase even if two sign errors would
//! cancel in a round trip.

#![cfg(feature = "alloc")]

extern crate alloc;

use alloc::sync::Arc;
use core::f32::consts::TAU;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{FftDirection, FftPlanner, num_complex::Complex32};

// An integration test links the same library as a no_std consumer. The
// test runner may support extra instructions that the target doesn't.
#[cfg(all(not(feature = "std"), target_arch = "x86_64"))]
#[test]
fn native_simd_requires_target_support() {
    use wavegraph_fft::{FftPlannerAvx, FftPlannerSse};

    assert_eq!(
        FftPlannerAvx::<f32>::new().is_ok(),
        cfg!(all(
            feature = "avx",
            target_feature = "avx",
            target_feature = "fma"
        ))
    );
    assert_eq!(
        FftPlannerSse::<f32>::new().is_ok(),
        cfg!(all(feature = "sse", target_feature = "sse4.1"))
    );
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn cached_plans_share_scratch_across_complex_blocks() {
    let mut planner = FftPlanner::<f32>::new();

    // Exercise two power-of-two frames and a nearby prime. A prime can
    // require more scratch than the number of samples in the block.
    for n in [1024_u16, 2048, 1031] {
        let len = usize::from(n);
        let forward = planner
            .plan_fft_forward(len)
            .expect("valid transform dimensions");
        let inverse = planner
            .plan_fft_inverse(len)
            .expect("valid transform dimensions");
        for (plan, direction) in [
            (&forward, FftDirection::Forward),
            (&inverse, FftDirection::Inverse),
        ] {
            assert_eq!(plan.len(), len);
            assert_eq!(plan.fft_direction(), direction);
            assert!(Arc::ptr_eq(
                plan,
                &planner.plan_fft(len, direction).expect("valid transform")
            ));
        }

        // Only one transform runs at a time. Give each exactly its reported
        // prefix of the same buffer. NaNs expose any reliance on zeroed
        // scratch, and later calls inherit whatever the last one left there.
        let analysis = forward.get_inplace_scratch_len();
        let synthesis = inverse.get_inplace_scratch_len();
        let mut scratch = vec![Complex32::new(f32::NAN, f32::NAN); analysis.max(synthesis)];
        let mut block = vec![Complex32::default(); len];

        // Moving the impulse from sample 1 to sample 2 changes the phase
        // between calls without changing the magnitude in any bin.
        for delay in [1_u16, 2] {
            block.fill(Complex32::default());
            block[usize::from(delay)] = Complex32::new(1.0, 1.0);
            forward
                .process_with_scratch(&mut block, &mut scratch[..analysis])
                .expect("valid transform dimensions");

            // Only sample d = delay contributes to bin k. Its phase lag in
            // radians is theta = 2*pi*k*d/n. Expanding (1+i) exp(-i theta)
            // gives (cos theta + sin theta) + i (cos theta - sin theta).
            for (k, bin) in (0..n).zip(&block) {
                let theta = TAU * f32::from(k) * f32::from(delay) / f32::from(n);
                let (sin, cos) = theta.sin_cos();
                assert!(
                    (bin.re - (cos + sin)).abs() < 1e-5 && (bin.im - (cos - sin)).abs() < 1e-5,
                    "n={n}, delay={delay}, bin {k} has unexpected value {bin:?}"
                );
            }

            // At sample d the inverse cancels the phase of all n terms.
            // Elsewhere they sum to zero. Divide by n once to recover 1+i.
            inverse
                .process_with_scratch(&mut block, &mut scratch[..synthesis])
                .expect("valid transform dimensions");
            for (i, sample) in (0..n).zip(&block) {
                let expected = if i == delay { 1.0 } else { 0.0 };
                assert!(
                    (sample.re / f32::from(n) - expected).abs() < 1e-5
                        && (sample.im / f32::from(n) - expected).abs() < 1e-5,
                    "n={n}, delay={delay}, inverse sample {i} has unexpected value {sample:?}"
                );
            }
        }
    }
}
