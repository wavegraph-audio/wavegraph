//! Compare both real FFT directions independently with the Fourier sums.
//! A round trip alone could miss errors that cancel between the two paths.

use core::f64::consts::TAU;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{
    Length, PackedRealFft, PackedRealPlan, RealFft, RealFftError, TransformError, TwiddleTable,
    num_complex::{Complex32, Complex64},
};

fn check_fourier_sums(plan: &RealFft<'_, f64>, n: u16) {
    let len = usize::from(n);
    let half = n / 2;
    assert_eq!(plan.len(), len);
    assert_eq!(plan.bins_len(), (0..=half).len());

    // An asymmetric input gives nonzero real and imaginary parts.
    // Poison the destination and scratch to expose unwritten cells.
    let input: Vec<_> = (0..n)
        .map(|j| (0.31 * f64::from(j)).sin() + (0.71 * f64::from(j)).cos())
        .collect();
    let poison = Complex64::new(f64::NAN, f64::NAN);
    let mut scratch = vec![poison; plan.get_scratch_len()];
    let mut bins = vec![poison; plan.bins_len()];
    plan.forward(&input, &mut bins, &mut scratch)
        .expect("valid transform dimensions");
    assert_eq!(bins[0].im, 0.0);
    assert_eq!(bins[len / 2].im, 0.0);

    // The in-place layout has one spare slot for Nyquist. Poison it
    // before packing, then check that the inverse clears it for reuse.
    let mut packed = vec![poison; plan.bins_len()];
    for (z, &[even, odd]) in packed.iter_mut().zip(input.as_chunks::<2>().0) {
        *z = Complex64::new(even, odd);
    }
    scratch.fill(poison);
    plan.forward_packed(&mut packed, &mut scratch)
        .expect("valid transform dimensions");
    assert_eq!(packed, bins);
    scratch.fill(poison);
    plan.inverse_packed(&mut packed, &mut scratch)
        .expect("valid transform dimensions");
    assert_eq!(packed[len / 2], Complex64::default());
    for (z, &[even, odd]) in packed.iter().zip(input.as_chunks::<2>().0) {
        assert!((z.re / f64::from(n) - even).abs() < 1e-10);
        assert!((z.im / f64::from(n) - odd).abs() < 1e-10);
    }

    // Bin k measures k cycles per block. The forward transform uses
    // a negative phase increment and keeps the nonnegative frequencies.
    for (k, bin) in (0..=half).zip(&bins) {
        let step = -TAU * f64::from(k) / f64::from(n);
        let mut sum = Complex64::default();
        for (j, x) in (0..n).zip(&input) {
            let (sin, cos) = (step * f64::from(j)).sin_cos();
            sum.re += x * cos;
            sum.im += x * sin;
        }
        assert!(
            (bin.re - sum.re).hypot(bin.im - sum.im) < 1e-10,
            "N={n}, bin {k}, got {bin:?}, expected {sum:?}"
        );
    }

    // Start synthesis from an unrelated spectrum. DC and Nyquist have
    // no imaginary component, so even NaNs in those lanes must be ignored.
    for (k, bin) in (0..=half).zip(&mut bins) {
        *bin = Complex64::new((0.23 * f64::from(k)).cos(), (0.37 * f64::from(k)).sin());
    }
    bins[0].im = f64::NAN;
    bins[len / 2].im = f64::NAN;
    let mut output = vec![f64::NAN; len];
    scratch.fill(poison);
    plan.inverse(&bins, &mut output, &mut scratch)
        .expect("valid transform dimensions");

    // Each interior bin contributes twice its real projection because
    // the negative frequency is its complex conjugate. DC is constant,
    // and the Nyquist component changes sign at each sample.
    for (j, &sample) in (0..n).zip(&output) {
        let step = TAU * f64::from(j) / f64::from(n);
        let sign = if j.is_multiple_of(2) { 1.0 } else { -1.0 };
        let mut sum = bins[0].re + sign * bins[len / 2].re;
        for (k, bin) in (1..half).zip(&bins[1..]) {
            let (sin, cos) = (step * f64::from(k)).sin_cos();
            sum += 2.0 * (bin.re * cos - bin.im * sin);
        }
        assert!(
            (sample - sum).abs() < 1e-10,
            "N={n}, sample {j}, got {sample}, expected {sum}"
        );
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn rejected_plans_leave_roots_untouched() {
    static TABLE: TwiddleTable<f32, 4> = TwiddleTable::<f32, 4>::new();
    let initial = [Complex32::new(7.0, 9.0); 4];
    let mut roots = initial;
    for (n, error) in [
        (0, RealFftError::InvalidLength),
        (1, RealFftError::InvalidLength),
        (3, RealFftError::InvalidLength),
        (6, RealFftError::NotPowerOfTwo),
        (16, RealFftError::TableTooShort),
    ] {
        assert_eq!(RealFft::new(n, &mut roots).err(), Some(error));
        assert_eq!(roots, initial);
        assert_eq!(RealFft::from_table(n, &TABLE).err(), Some(error));
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn borrowed_plans_match_fourier_sums() {
    static TABLE: TwiddleTable<f64, 32> = TwiddleTable::<f64, 32>::new();
    for n in [2_u16, 4, 8, 16, 32, 64] {
        let len = usize::from(n);
        let mut roots = [Complex64::default(); 32];
        let dynamic = RealFft::new(len, &mut roots[..len / 2]).expect("power of two");
        let shared = RealFft::from_table(len, &TABLE).expect("table covers this length");
        for plan in [&dynamic, &shared] {
            assert_eq!(plan.get_scratch_len(), 0);
            check_fourier_sums(plan, n);
        }
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn borrowed_packed_plan_rejects_wrong_sizes_and_remains_usable() {
    // Taking the resource by value also exercises forwarding through &mut F.
    fn check(mut fft: impl PackedRealFft<Error = TransformError>) {
        assert_eq!(fft.bins_len(), 3);
        let original = [Complex32::new(7., 9.); 4];
        let mut data = original;
        for len in [0, 2, 4] {
            let error = Err(TransformError::LengthMismatch);
            assert_eq!(fft.forward_packed(&mut data[..len]), error);
            assert_eq!(data, original);
            assert_eq!(fft.inverse_packed(&mut data[..len]), error);
            assert_eq!(data, original);
        }

        // For [1, 2, 3, 4], DC is the sum, Nyquist the alternating
        // sum, and bin one uses weights [1, -i, -1, i].
        let mut bins = [
            Complex32::new(1., 2.),
            Complex32::new(3., 4.),
            Complex32::new(f32::NAN, f32::NAN),
        ];
        fft.forward_packed(&mut bins).expect("four samples");
        assert_eq!(bins[0], Complex32::new(10., 0.));
        assert_eq!(bins[1], Complex32::new(-2., 2.));
        assert_eq!(bins[2], Complex32::new(-2., 0.));

        // Neither endpoint has an imaginary component. Ignore both
        // poisoned lanes and restore the sample pairs with gain four.
        bins[0].im = f32::NAN;
        bins[2].im = f32::NAN;
        fft.inverse_packed(&mut bins).expect("three bins");
        assert_eq!(bins[0], Complex32::new(4., 8.));
        assert_eq!(bins[1], Complex32::new(12., 16.));
        assert_eq!(bins[2], Complex32::default());
    }

    let mut roots = [Complex32::default(); 2];
    let plan = RealFft::new(4, &mut roots).expect("power of two");
    let mut fft = PackedRealPlan::new(plan, &mut []).expect("borrowed plan needs no scratch");
    check(&mut fft);
}

#[cfg(feature = "alloc")]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn planned_packed_fft_checks_scratch_at_setup_and_reuses_it() {
    // The inner 101-point prime transform requires scratch on every backend.
    let mut planner = wavegraph_fft::FftPlanner::<f64>::new();
    let plan = planner.plan_fft_real(202).expect("even length");
    let required = plan.get_scratch_len();
    let mut scratch = vec![Complex64::new(7., 9.); required];
    let short = required.checked_sub(1).expect("prime FFT needs scratch");
    assert_eq!(
        PackedRealPlan::new(plan, &mut scratch[..short]).err(),
        Some(TransformError::InsufficientScratch)
    );
    assert!(scratch.iter().all(|&z| z == Complex64::new(7., 9.)));

    let plan = planner.plan_fft_real(202).expect("even length");
    let mut fft = PackedRealPlan::new(plan, &mut scratch).expect("exact scratch");
    let mut bins = [Complex64::default(); 102];
    assert_eq!(fft.bins_len(), bins.len());
    // An impulse delayed by half the block has spectrum exp(-i*pi*k)
    // = (-1)^k. Sample 101 occupies the imaginary lane of pair 50.
    bins[50].im = 1.;
    fft.forward_packed(&mut bins).expect("analysis");
    for (k, bin) in bins.iter().enumerate() {
        let sign = if k.is_multiple_of(2) { 1. } else { -1. };
        assert!((bin.re - sign).hypot(bin.im) < 1e-10);
    }
    fft.inverse_packed(&mut bins).expect("synthesis");
    for (i, pair) in bins.iter().enumerate() {
        let expected = if i == 50 { 202. } else { 0. };
        assert!(pair.re.hypot(pair.im - expected) < 1e-10);
    }
}

#[cfg(feature = "alloc")]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn planned_transforms_match_fourier_sums() {
    // Odd half lengths have no self-paired interior bin. Include a
    // large prime half length to exercise a composite FFT workspace.
    let mut planner = wavegraph_fft::FftPlanner::<f64>::new();
    for n in [0, 1, 3] {
        assert_eq!(
            planner.plan_fft_real(n).err(),
            Some(RealFftError::InvalidLength)
        );
    }
    for n in [2_u16, 4, 6, 10, 14, 18, 30, 60, 128, 194] {
        let plan = planner.plan_fft_real(usize::from(n)).expect("even length");
        check_fourier_sums(&plan, n);
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn one_static_table_serves_both_audio_block_sizes() {
    static TABLE: TwiddleTable<f32, 1024> = TwiddleTable::<f32, 1024>::new();
    for n in [1024_u16, 2048] {
        let scale = f32::from(n);
        let plan = RealFft::from_table(usize::from(n), &TABLE).expect("valid table");
        let mut input = [0.0; 2048];
        let input = &mut input[..plan.len()];

        // Mix DC, Nyquist, a quarter-rate sine, and two lower tones.
        // The period-four sequence avoids rounding at the quadrant axes.
        for (j, x) in (0..n).zip(input.iter_mut()) {
            let phase = core::f32::consts::TAU * f32::from(j) / scale;
            let nyquist = if j.is_multiple_of(2) { 0.125 } else { -0.125 };
            let quarter = [0.0, 0.5, 0.0, -0.5][usize::from(j & 3)];
            *x = 0.25 + nyquist + quarter + 0.5 * (3.0 * phase).cos() + 0.25 * (7.0 * phase).sin();
        }

        // Interior tones split equally between positive and negative
        // frequencies. A sine has negative imaginary weight at +k.
        let mut bins = [Complex32::default(); 1025];
        let bins = &mut bins[..plan.bins_len()];
        plan.forward(input, bins, &mut [])
            .expect("valid transform dimensions");
        for (k, bin) in (0..=n / 2).zip(bins.iter()) {
            let (re, im) = match k {
                0 | 3 => (0.25, 0.0),
                7 => (0.0, -0.125),
                k if k == n / 4 => (0.0, -0.25),
                k if k == n / 2 => (0.125, 0.0),
                _ => (0.0, 0.0),
            };
            assert!((bin.re / scale - re).hypot(bin.im / scale - im) < 1e-5);
        }

        // The round-trip gain is N even though the complex FFT has
        // length N/2. Normalize exactly once after the inverse.
        let mut output = [0.0; 2048];
        plan.inverse(bins, &mut output[..plan.len()], &mut [])
            .expect("valid transform dimensions");
        for (x, y) in input.iter().zip(output) {
            assert!((x - y / scale).abs() < 1e-5);
        }
    }
}
