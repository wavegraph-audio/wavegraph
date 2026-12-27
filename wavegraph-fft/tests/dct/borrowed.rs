//! Check the direct use of FFT kernels without a planner or a heap.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{
    Fft, FftDirection, Length,
    algorithm::{
        Radix2,
        butterflies::{Butterfly3, Butterfly9},
    },
    dct::{Dct4, Dct4ViaFft, Dst4, RequiredScratch},
    num_complex::{Complex32, Complex64},
};

fn check_type4(fft: &impl Fft<f64>) {
    let mut rotations = [Complex64::default(); 9];
    let plan = Dct4ViaFft::new(fft, &mut rotations).expect("valid plan");
    let n = u16::try_from(plan.len()).expect("short transform");
    assert_eq!(plan.get_scratch_len(), plan.len());

    // Nonzero, asymmetric values expose errors in the odd sample reversal.
    let mut input = [0.0; 18];
    let input = &mut input[..plan.len()];
    for (j, x) in (0..n).zip(input.iter_mut()) {
        *x = (0.7 * f64::from(j)).cos();
    }
    for sine in [false, true] {
        let mut scratch = [f64::NAN; 19];
        let mut actual = [0.0; 18];
        let actual = &mut actual[..plan.len()];
        actual.copy_from_slice(input);
        if sine {
            plan.process_dst4_with_scratch(actual, &mut scratch)
                .expect("valid dimensions");
        } else {
            plan.process_dct4_with_scratch(actual, &mut scratch)
                .expect("valid dimensions");
        }
        assert!(scratch[plan.len()].is_nan());

        // Check each bin independently using the two half-sample offsets.
        for (k, &bin) in (0..n).zip(actual.iter()) {
            let step = core::f64::consts::PI * (f64::from(k) + 0.5) / f64::from(n);
            let expected = (0..n)
                .zip(input.iter())
                .map(|(j, x)| {
                    let angle = step * (f64::from(j) + 0.5);
                    x * if sine { angle.sin() } else { angle.cos() }
                })
                .sum::<f64>();
            assert!((expected - bin).abs() < 1e-11);
        }
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn mp3_block_lengths_match_direct_sums() {
    check_type4(&Butterfly3::new(FftDirection::Forward));
    check_type4(&Butterfly9::new(FftDirection::Forward));
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn fixed_type4_matches_the_generated_plan() {
    let fft = Butterfly9::new(FftDirection::Forward);
    let mut rotations = [Complex32::default(); 9];
    let generated = Dct4ViaFft::new(&fft, &mut rotations).expect("valid plan");
    let fixed = Dct4ViaFft::F32_18;
    assert_eq!(fixed.len(), generated.len());
    assert_eq!(fixed.get_scratch_len(), generated.get_scratch_len());

    // An impulse at j exposes column j of the transform. Together these
    // exercise every rotation and every butterfly path in the static plan.
    for j in 0..18 {
        let mut expected = [0.0; 18];
        expected[j] = 1.0;
        let mut actual = expected;
        let mut separate = [f32::NAN; 18];
        fixed.process_dct4_immutable(&actual, &mut separate);
        generated
            .process_dct4_with_scratch(&mut expected, &mut [f32::NAN; 18])
            .expect("valid dimensions");
        fixed
            .process_dct4_with_scratch(&mut actual, &mut [f32::NAN; 18])
            .expect("valid dimensions");
        assert_eq!(actual.map(f32::to_bits), expected.map(f32::to_bits));
        assert_eq!(separate.map(f32::to_bits), expected.map(f32::to_bits));
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn borrowed_radix2_scales_a_round_trip_by_half_the_length() {
    let mut roots = [Complex32::default(); 256];
    let fft = Radix2::new(512, FftDirection::Forward, &mut roots).expect("power of two");
    let mut rotations = [Complex32::default(); 512];
    let plan = Dct4ViaFft::new(&fft, &mut rotations).expect("valid plan");

    // A single nonzero sample makes any leakage to another index visible.
    let mut samples = [0.0; 1024];
    samples[37] = 1.0;
    let mut work = [f32::NAN; 1024];
    plan.process_dct4_with_scratch(&mut samples, &mut work)
        .expect("valid dimensions");
    plan.process_dct4_with_scratch(&mut samples, &mut work)
        .expect("valid dimensions");
    for (j, x) in samples.iter().enumerate() {
        let expected = if j == 37 { 1.0 } else { 0.0 };
        assert!((x / 512.0 - expected).abs() < 1e-5);
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn rejects_short_scratch() {
    let fft = Butterfly3::<f32>::new(FftDirection::Forward);
    let mut rotations = [Complex32::default(); 3];
    let plan = Dct4ViaFft::new(&fft, &mut rotations).expect("valid plan");
    let mut block = [1.0; 6];
    let mut work = [2.0; 5];
    assert_eq!(
        plan.process_dct4_with_scratch(&mut block, &mut work),
        Err(wavegraph_fft::TransformError::InsufficientScratch)
    );
    assert_eq!(block, [1.0; 6]);
    assert_eq!(work, [2.0; 5]);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn rejects_direction_and_missing_rotations_before_table_writes() {
    use wavegraph_fft::TransformError;
    let mut rotations = [Complex32::new(1.0, 2.0); 3];
    let initial = rotations;
    let inverse = Butterfly3::new(FftDirection::Inverse);
    assert_eq!(
        Dct4ViaFft::new(&inverse, &mut rotations).err(),
        Some(TransformError::InvalidDirection)
    );
    let forward = Butterfly3::new(FftDirection::Forward);
    assert_eq!(
        Dct4ViaFft::new(&forward, &mut rotations[..2]).err(),
        Some(TransformError::LengthMismatch)
    );
    assert_eq!(rotations, initial);
}
