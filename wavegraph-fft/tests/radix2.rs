//! Check the borrowed radix-2 plan against the Fourier sum and a tone whose
//! spectrum is known at the block sizes used for audio analysis.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{
    Fft, FftDirection, TwiddleTable,
    algorithm::{Radix2, butterflies::Butterfly8},
    num_complex::{Complex32, Complex64},
};

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn batched_modes_match_direct_fourier_sum() {
    static TABLE: TwiddleTable<f64, 16> = TwiddleTable::<f64, 16>::new();
    // Distinct samples in both lanes reveal swaps within and between
    // blocks. Even the longest transform processes two different blocks.
    let input: [_; 64] = core::array::from_fn(|i| {
        let t = f64::from(u16::try_from(i).expect("index below 64"));
        Complex64::new(t.sin(), (0.5 * t).cos())
    });

    for n in [1_u16, 2, 4, 8, 16, 32] {
        let len = usize::from(n);
        for (direction, sign) in [(FftDirection::Forward, -1.0), (FftDirection::Inverse, 1.0)] {
            let mut roots = [Complex64::default(); 16];
            let plan = Radix2::new(len, direction, &mut roots[..len / 2]).expect("power of two");
            assert_eq!(plan.get_inplace_scratch_len(), 0);
            assert_eq!(plan.get_outofplace_scratch_len(), 0);
            assert_eq!(plan.get_immutable_scratch_len(), 0);

            // Compute each bin k directly from the original samples x[j].
            // The sign changes the angle of the unit vector multiplying
            // x[j]. Neither direction divides the sum by n.
            let mut inplace = input;
            plan.process_with_scratch(&mut inplace, &mut [])
                .expect("valid transform dimensions");
            for (samples, bins) in input.chunks_exact(len).zip(inplace.chunks_exact(len)) {
                for (k, bin) in (0..n).zip(bins) {
                    let step = sign * core::f64::consts::TAU * f64::from(k) / f64::from(n);
                    let mut sum = Complex64::default();
                    for (j, x) in (0..n).zip(samples) {
                        let (sin, cos) = (step * f64::from(j)).sin_cos();
                        sum.re += x.re * cos - x.im * sin;
                        sum.im += x.re * sin + x.im * cos;
                    }
                    assert!(
                        (bin.re - sum.re).hypot(bin.im - sum.im) < 1e-11,
                        "{direction}, n={n}, bin {k}: {bin:?} vs {sum:?}"
                    );
                }
            }

            // Reusing the largest table changes the stride at every stage.
            // Its roots can differ slightly from runtime trigonometry.
            let shared = Radix2::from_table(len, direction, &TABLE).expect("valid length");
            let mut result = input;
            shared
                .process(&mut result)
                .expect("valid transform dimensions");
            for (a, b) in result.iter().zip(inplace) {
                assert!((a.re - b.re).hypot(a.im - b.im) < 1e-11);
            }

            // Both separate-output paths must write every bin. Poison the
            // destination between calls to expose a skipped block.
            let poison = Complex64::new(f64::NAN, f64::NAN);
            let mut output = [poison; 64];
            let mut source = input;
            plan.process_immutable_with_scratch(&source, &mut output, &mut [])
                .expect("valid transform dimensions");
            assert_eq!(source, input);
            assert_eq!(output, inplace);
            output.fill(poison);
            plan.process_outofplace_with_scratch(&mut source, &mut output, &mut [])
                .expect("valid transform dimensions");
            assert_eq!(output, inplace);
        }
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn shared_roots_resolve_consecutive_tones() {
    for n in [1024_u16, 2048] {
        let len = usize::from(n);
        let scale = f32::from(n);
        let mut roots = [Complex32::default(); 1024];
        let forward = Radix2::new(len, FftDirection::Forward, &mut roots).expect("power of two");
        let inverse = forward.with_direction(FftDirection::Inverse);
        let mut input = [Complex32::default(); 2048];

        // For a complex tone with m cycles per block, bin m adds n
        // copies of 1. Every other bin sums equally spaced roots of unity
        // to zero. Changing m makes stale bins visible on the second call.
        for m in [3_u16, 11] {
            let step = core::f32::consts::TAU * f32::from(m) / scale;
            for (j, x) in (0..n).zip(&mut input) {
                *x = Complex32::from_polar(1.0, step * f32::from(j));
            }
            let mut block = input;
            forward
                .process(&mut block[..len])
                .expect("valid transform dimensions");
            for (k, bin) in (0..n).zip(&block) {
                let expected = if k == m { 1.0 } else { 0.0 };
                assert!(
                    (bin.re / scale - expected).abs() < 1e-5 && (bin.im / scale).abs() < 1e-5,
                    "n={n}, tone {m}, bin {k}: {bin:?}"
                );
            }

            // Cancel the gain n only after synthesis so an inverse that
            // already normalized its output would fail this check.
            inverse
                .process(&mut block[..len])
                .expect("valid transform dimensions");
            for (sample, x) in block[..len].iter().zip(input.iter()) {
                assert!((sample.re / scale - x.re).abs() < 1e-5);
                assert!((sample.im / scale - x.im).abs() < 1e-5);
            }
        }
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn fixed_butterfly_matches_borrowed_plan() {
    // An impulse at index one visits every eighth root of unity in
    // order. A complex amplitude exercises both lanes of each product.
    let mut input = [Complex32::default(); 8];
    input[1] = Complex32::new(0.25, -0.75);

    for direction in [FftDirection::Forward, FftDirection::Inverse] {
        let mut roots = [Complex32::default(); 4];
        let plan = Radix2::new(8, direction, &mut roots).expect("power of two");
        let mut expected = input;
        plan.process(&mut expected)
            .expect("valid transform dimensions");

        let mut actual = input;
        Butterfly8::new(direction)
            .process_with_scratch(&mut actual, &mut [])
            .expect("valid transform dimensions");
        for (a, b) in actual.iter().zip(expected) {
            assert!((a.re - b.re).hypot(a.im - b.im) < 1e-6);
        }
    }
}

/// A unit impulse at j isolates column j of the Fourier matrix. On a
/// large block, probe each individual index bit and then all bits at once.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "0 <= j,k < n <= 2048 bounds the integer phase. The error is computed in f64."
)]
fn shared_table_impulse_phases() {
    static TABLE: TwiddleTable<f32, 1024> = TwiddleTable::<f32, 1024>::new();
    let mut data = [Complex32::default(); 2048];
    for bits in 0..=11 {
        let n = 1_u16 << bits;
        let block = &mut data[..usize::from(n)];
        for (direction, sign) in [(FftDirection::Forward, -1.0), (FftDirection::Inverse, 1.0)] {
            let plan = Radix2::from_table(block.len(), direction, &TABLE).expect("valid length");
            for j in 0..n {
                // Test every column through 32 points. At larger sizes,
                // one bit at a time isolates each stage, and j = n - 1
                // exercises the complete chain of rotations.
                if n > 32 && !j.is_power_of_two() && j != n - 1 {
                    continue;
                }
                block.fill(Complex32::default());
                block[usize::from(j)].re = 1.0;
                plan.process(block).expect("valid transform dimensions");

                // Derive each phase directly from j*k mod N, independent
                // of the table, permutation, and order of the stages.
                for (k, bin) in (0..n).zip(block.iter()) {
                    let phase = u32::from(j) * u32::from(k) % u32::from(n);
                    let angle = sign * core::f64::consts::TAU * f64::from(phase) / f64::from(n);
                    let (im, re) = angle.sin_cos();
                    let error = (f64::from(bin.re) - re).hypot(f64::from(bin.im) - im);

                    // Allow rounding across at most eleven complex products.
                    // The threshold is an empirical regression check.
                    assert!(error < 2e-6, "{direction} n={n} j={j} k={k} err={error}");
                }
            }
        }
    }
}
