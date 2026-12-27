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
    let inner = Dct4ViaFft::new(&fft, &mut rotations).expect("valid plan");

    // Asymmetry makes a reversed window or a swapped pair of inputs visible.
    let mut window = [0.0; 16];
    let mut samples = [0.0; 16];
    for (n, (w, x)) in (0_u16..).zip(window.iter_mut().zip(&mut samples)) {
        *w = f64::from(n) / 16.0;
        *x = f64::from(n).sin();
    }
    let plan = MdctViaDct4::borrowed(&inner, &window).expect("valid plan");
    let mut scratch = [0.0; 16];
    assert_eq!(plan.get_scratch_len(), scratch.len());

    let mut bins = [f64::NAN; 8];
    let (a, b) = samples.split_at(8);
    plan.process_mdct_with_scratch(a, b, &mut bins, &mut scratch)
        .expect("valid dimensions");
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
    plan.process_imdct_with_scratch(&bins, a, b, &mut scratch)
        .expect("valid dimensions");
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
    let inner = Dct4ViaFft::new(&fft, &mut rotations).expect("valid plan");

    for shape in [Window::Rectangular, Window::Sine, Window::Vorbis] {
        let mut window = [0.0; 16];
        shape.fill_invertible(&mut window);
        let plan = MdctViaDct4::borrowed(&inner, &window).expect("valid plan");
        let mut scratch = [0.0; 16];

        // Analyze (left, center) and (center, right). Only the center
        // receives both contributions needed for reconstruction.
        let left = [0.5; 8];
        let center = [1.0, 0.0, -0.2, 0.3, 0.4, -0.5, 0.6, -0.7];
        let right = [-0.25; 8];
        let mut bins = [0.0; 8];
        let mut reconstructed = [0.0; 8];
        plan.process_mdct_with_scratch(&left, &center, &mut bins, &mut scratch)
            .expect("valid dimensions");
        plan.process_imdct_with_scratch(&bins, &mut [0.0; 8], &mut reconstructed, &mut scratch)
            .expect("valid dimensions");
        plan.process_mdct_with_scratch(&center, &right, &mut bins, &mut scratch)
            .expect("valid dimensions");
        plan.process_imdct_with_scratch(&bins, &mut reconstructed, &mut [0.0; 8], &mut scratch)
            .expect("valid dimensions");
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
    let rectangular = planner.plan_mdct(18, window_fn::one).expect("valid plan");
    let sine = planner.plan_mdct(18, window_fn::mp3).expect("valid plan");
    let mut input = [0.0; 18];
    input[0] = 1.0;
    let mut full = [0.0; 18];
    let mut tapered = [0.0; 18];

    let mut scratch = vec![0.0; rectangular.get_scratch_len().max(sine.get_scratch_len())];
    rectangular
        .process_mdct_with_scratch(&input, &[0.0; 18], &mut full, &mut scratch)
        .expect("valid dimensions");
    sine.process_mdct_with_scratch(&input, &[0.0; 18], &mut tapered, &mut scratch)
        .expect("valid dimensions");
    assert!(full[0] > 0.5);
    let gain = (core::f64::consts::PI / 72.0).sin();
    for (a, b) in full.into_iter().zip(tapered) {
        close(b, a * gain);
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn rejects_window_with_one_missing_sample() {
    let fft = Butterfly4::<f64>::new(FftDirection::Forward);
    let mut rotations = [Complex64::default(); 4];
    let inner = Dct4ViaFft::new(&fft, &mut rotations).expect("valid plan");
    assert_eq!(
        MdctViaDct4::borrowed(&inner, &[1.0; 15]).err(),
        Some(wavegraph_fft::TransformError::LengthMismatch)
    );
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn rejects_short_synthesis_workspace() {
    let fft = Butterfly4::<f64>::new(FftDirection::Forward);
    let mut rotations = [Complex64::default(); 4];
    let inner = Dct4ViaFft::new(&fft, &mut rotations).expect("valid plan");
    let plan = MdctViaDct4::borrowed(&inner, &[1.0; 16]).expect("valid plan");
    let mut a = [1.0; 8];
    let mut b = [2.0; 8];
    let mut work = [3.0; 15];
    assert_eq!(
        plan.process_imdct_with_scratch(&[1.0; 8], &mut a, &mut b, &mut work),
        Err(wavegraph_fft::TransformError::InsufficientScratch)
    );
    assert_eq!(a, [1.0; 8]);
    assert_eq!(b, [2.0; 8]);
    assert_eq!(work, [3.0; 15]);
}

#[cfg(feature = "alloc")]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn validates_allocated_windows_and_preserves_sharing() {
    use wavegraph_fft::{TransformError, dct::DctPlanner, mdct::window_fn};
    fn shareable(_: &(impl Send + Sync)) {}
    let mut planner = DctPlanner::<f64>::new();
    shareable(&planner.plan_mdct(8, window_fn::one).expect("valid plan"));
    assert_eq!(
        window_fn::mp3::<f64>(usize::MAX),
        Err(TransformError::SizeOverflow)
    );
    assert_eq!(
        planner.plan_mdct(3, window_fn::mp3).err(),
        Some(TransformError::InvalidLength)
    );
    assert_eq!(
        planner.plan_mdct(8, |_| Ok(vec![0.0; 15])).err(),
        Some(TransformError::LengthMismatch)
    );
    assert_eq!(
        planner
            .plan_mdct(8, |_| Err(TransformError::UnsupportedLength))
            .err(),
        Some(TransformError::UnsupportedLength)
    );
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn borrows_a_thread_local_transform() {
    use core::cell::Cell;
    use wavegraph_fft::{Length, TransformError, dct::Dct4};

    // Instrument the actual DCT-IV. Cell permits access only on this thread.
    struct Local<'a, D>(&'a D, Cell<bool>);
    impl<D: Length> Length for Local<'_, D> {
        fn len(&self) -> usize {
            self.0.len()
        }
    }
    impl<D: RequiredScratch> RequiredScratch for Local<'_, D> {
        fn get_scratch_len(&self) -> usize {
            self.0.get_scratch_len()
        }
    }
    impl<D: Dct4<f64>> Dct4<f64> for Local<'_, D> {
        fn process_dct4_with_scratch(
            &self,
            buffer: &mut [f64],
            work: &mut [f64],
        ) -> Result<(), TransformError> {
            self.1.set(true);
            self.0.process_dct4_with_scratch(buffer, work)
        }
    }
    let fft = Butterfly4::<f64>::new(FftDirection::Forward);
    let mut rotations = [Complex64::default(); 4];
    let dct = Dct4ViaFft::new(&fft, &mut rotations).expect("valid FFT");
    let local = Local(&dct, Cell::new(false));
    let plan = MdctViaDct4::borrowed(&local, &[1.0; 16]).expect("valid frame");
    let mut bins = [1.0; 8];
    let mut work = [2.0; 16];
    assert_eq!(
        plan.process_mdct_with_scratch(&[1.0; 8], &[1.0; 7], &mut bins, &mut work),
        Err(TransformError::LengthMismatch)
    );
    assert_eq!(bins, [1.0; 8]);
    assert_eq!(work, [2.0; 16]);
    assert!(!local.1.get());
    plan.process_mdct_with_scratch(&[1.0; 8], &[1.0; 8], &mut bins, &mut work)
        .expect("complete frame");
    assert!(local.1.get());
}
