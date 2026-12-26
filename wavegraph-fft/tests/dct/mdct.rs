//! Check both sides of the windowed cosine matrix and its overlapping inverse.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{
    FftDirection,
    algorithm::butterflies::Butterfly4,
    dct::{Dct4ViaFft, RequiredScratch},
    mdct::{Mdct, MdctViaDct4, window_fn::Window},
    num_complex::Complex64,
};

// Evaluate the defining sum independently of the fold and the DCT-IV.
// Each row is one cosine, shifted by N/2 = 4 samples for N = 8.
fn kernel(n: u16, k: u16) -> f64 {
    let angle = core::f64::consts::PI / 8.0 * (f64::from(n) + 4.5) * (f64::from(k) + 0.5);
    angle.cos()
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-11, "{actual} vs {expected}");
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn borrowed_transform_matches_cosine_matrix_and_transpose() {
    let fft = Butterfly4::<f64>::new(FftDirection::Forward);
    let mut rotations = [Complex64::default(); 4];
    let inner = Dct4ViaFft::new(&fft, &mut rotations);

    // Asymmetry makes a reversed window or a swapped pair of inputs visible.
    let mut window = [0.0; 16];
    let mut samples = [0.0; 16];
    for (n, (w, x)) in (0_u16..).zip(window.iter_mut().zip(&mut samples)) {
        *w = f64::from(n) / 16.0;
        *x = f64::from(n).sin();
    }
    let plan = MdctViaDct4::borrowed(&inner, &window);
    let mut scratch = [0.0; 16];
    assert_eq!(plan.get_scratch_len(), scratch.len());

    let mut bins = [f64::NAN; 8];
    let (a, b) = samples.split_at(8);
    plan.process_mdct_with_scratch(a, b, &mut bins, &mut scratch);
    for (k, &bin) in (0..).zip(&bins) {
        let expected = (0..)
            .zip(samples.iter().zip(window))
            .map(|(n, (x, w))| x * w * kernel(n, k))
            .sum();
        close(bin, expected);
    }

    // Nonzero destinations detect overwriting instead of overlap-add.
    let mut output = [0.25; 16];
    let (a, b) = output.split_at_mut(8);
    scratch.fill(f64::NAN);
    plan.process_imdct_with_scratch(&bins, a, b, &mut scratch);
    for (n, (&sample, w)) in (0..).zip(output.iter().zip(window)) {
        let sum: f64 = (0..).zip(bins).map(|(k, x)| x * kernel(n, k)).sum();
        close(sample, 0.25 + w * sum);
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn neighboring_frames_cancel_aliases() {
    let fft = Butterfly4::<f64>::new(FftDirection::Forward);
    let mut rotations = [Complex64::default(); 4];
    let inner = Dct4ViaFft::new(&fft, &mut rotations);

    for shape in [Window::Rectangular, Window::Sine, Window::Vorbis] {
        let mut window = [0.0; 16];
        shape.fill_invertible(&mut window);
        let plan = MdctViaDct4::borrowed(&inner, &window);
        let mut scratch = [0.0; 16];

        // Analyze (left, center) and (center, right). Only the center
        // receives both contributions needed for reconstruction.
        let left = [0.5; 8];
        let center = [1.0, 0.0, -0.2, 0.3, 0.4, -0.5, 0.6, -0.7];
        let right = [-0.25; 8];
        let mut bins = [0.0; 8];
        let mut reconstructed = [0.0; 8];
        plan.process_mdct_with_scratch(&left, &center, &mut bins, &mut scratch);
        plan.process_imdct_with_scratch(&bins, &mut [0.0; 8], &mut reconstructed, &mut scratch);
        plan.process_mdct_with_scratch(&center, &right, &mut bins, &mut scratch);
        plan.process_imdct_with_scratch(&bins, &mut reconstructed, &mut [0.0; 8], &mut scratch);
        for (actual, expected) in reconstructed.into_iter().zip(center) {
            close(actual, expected);
        }
    }
}

#[cfg(feature = "alloc")]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn planner_keeps_equal_length_windows_distinct() {
    use wavegraph_fft::{dct::DctPlanner, mdct::window_fn};

    // The two plans may share the same DCT-IV. The impulse at index 0
    // must still pick up the first coefficient of the requested window.
    let mut planner = DctPlanner::<f64>::new();
    let rectangular = planner.plan_mdct(18, window_fn::one);
    let sine = planner.plan_mdct(18, window_fn::mp3);
    let mut input = [0.0; 18];
    input[0] = 1.0;
    let mut full = [0.0; 18];
    let mut tapered = [0.0; 18];

    let mut scratch = vec![0.0; rectangular.get_scratch_len().max(sine.get_scratch_len())];
    rectangular.process_mdct_with_scratch(&input, &[0.0; 18], &mut full, &mut scratch);
    sine.process_mdct_with_scratch(&input, &[0.0; 18], &mut tapered, &mut scratch);
    assert!(full[0] > 0.5);
    let gain = (core::f64::consts::PI / 72.0).sin();
    for (a, b) in full.into_iter().zip(tapered) {
        close(b, a * gain);
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[should_panic(expected = "wrong MDCT window length")]
fn rejects_window_with_one_missing_sample() {
    let fft = Butterfly4::<f64>::new(FftDirection::Forward);
    let mut rotations = [Complex64::default(); 4];
    let inner = Dct4ViaFft::new(&fft, &mut rotations);
    let _ = MdctViaDct4::borrowed(&inner, &[1.0; 15]);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[should_panic(expected = "short MDCT scratch buffer")]
fn rejects_short_synthesis_workspace() {
    let fft = Butterfly4::<f64>::new(FftDirection::Forward);
    let mut rotations = [Complex64::default(); 4];
    let inner = Dct4ViaFft::new(&fft, &mut rotations);
    let plan = MdctViaDct4::borrowed(&inner, &[1.0; 16]);
    plan.process_imdct_with_scratch(&[1.0; 8], &mut [0.0; 8], &mut [0.0; 8], &mut [0.0; 15]);
}
