//! Compare every planned cosine and sine transform against its defining sum.
//! A round trip alone can conceal matching sign, scaling, and indexing errors.

extern crate alloc;

use alloc::sync::Arc;
use core::f64::consts::PI;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::dct::DctPlanner;

// Wang and Hunt (1985), section 9, with RustDCT's
// unnormalized scaling. The sample and bin offsets choose the reflection
// axes independently. The span is half the period of the extended signal.
fn check_bins(
    name: &str,
    input: &[f64],
    output: &[f64],
    basis: fn(f64) -> f64,
    [sample_offset, bin_offset, shift]: [f64; 3],
) {
    let n = u16::try_from(input.len()).expect("small reference transform");
    let span = f64::from(n) + shift;
    for (k, &actual) in (0..n).zip(output) {
        let step = PI * (f64::from(k) + bin_offset) / span;
        let mut expected = 0.0;
        for (j, &x) in (0..n).zip(input) {
            // A sample on a reflection axis belongs to both adjacent
            // blocks. Count it once by giving each copy half weight.
            // All offsets and spans here are exact multiples of 1/2.
            let t = f64::from(j) + sample_offset;
            let weight = if t == 0.0 || t == span { 0.5 } else { 1.0 };
            expected += weight * x * basis(step * t);
        }
        assert!(
            (actual - expected).abs() < 1e-10,
            "{name}, length {n}, bin {k}, got {actual}, expected {expected}"
        );
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn planned_transforms_match_definitions() {
    let mut planner = DctPlanner::<f64>::new();

    // Cover fixed butterflies, split radix, and lengths on both sides
    // of the cutoffs between direct sums and FFT-based plans.
    for n in [
        1_u16, 2, 3, 4, 5, 6, 7, 8, 9, 10, 16, 17, 18, 24, 25, 32, 44, 45, 46, 64, 100, 128,
    ] {
        // An asymmetric signal with nonzero endpoints makes either a
        // reversal or a missing half weight visible in the spectrum.
        let input: Vec<_> = (0..n)
            .map(|j| {
                let t = f64::from(j);
                (0.37 * t).sin() + (0.81 * t).cos()
            })
            .collect();

        macro_rules! check {
            ($plan:ident, $process:ident, $basis:ident, $grid:expr) => {{
                let plan = planner.$plan(input.len()).expect("valid plan");
                assert_eq!(plan.len(), input.len());

                // Check the advertised minimum with NaN-filled
                // scratch, then repeat with a larger workspace. An odd
                // extra element also detects a cast of the whole buffer
                // to complex pairs before trimming the unused tail.
                let mut scratch = vec![f64::NAN; plan.get_scratch_len()];
                let mut result = input.clone();
                plan.$process(&mut result, &mut scratch)
                    .expect("valid dimensions");
                check_bins(stringify!($plan), &input, &result, f64::$basis, $grid);

                scratch.fill(f64::NAN);
                scratch.push(1234.5);
                let mut repeated = input.clone();
                plan.$process(&mut repeated, &mut scratch)
                    .expect("valid dimensions");
                assert_eq!(scratch.last(), Some(&1234.5));
                assert_eq!(repeated, result);
            }};
        }

        // Each row specifies the sample offset, bin offset, and shift of
        // the span relative to N. A one-point DCT-I has zero span.
        if n > 1 {
            check!(plan_dct1, process_dct1_with_scratch, cos, [0.0, 0.0, -1.0]);
        }
        check!(plan_dct2, process_dct2_with_scratch, cos, [0.5, 0.0, 0.0]);
        check!(plan_dct3, process_dct3_with_scratch, cos, [0.0, 0.5, 0.0]);
        check!(plan_dct4, process_dct4_with_scratch, cos, [0.5, 0.5, 0.0]);
        check!(plan_dct5, process_dct5_with_scratch, cos, [0.0, 0.0, -0.5]);
        check!(plan_dct6, process_dct6_with_scratch, cos, [0.5, 0.0, -0.5]);
        check!(plan_dct7, process_dct7_with_scratch, cos, [0.0, 0.5, -0.5]);
        check!(plan_dct8, process_dct8_with_scratch, cos, [0.5, 0.5, 0.5]);

        check!(plan_dst1, process_dst1_with_scratch, sin, [1.0, 1.0, 1.0]);
        check!(plan_dst2, process_dst2_with_scratch, sin, [0.5, 1.0, 0.0]);
        check!(plan_dst3, process_dst3_with_scratch, sin, [1.0, 0.5, 0.0]);
        check!(plan_dst4, process_dst4_with_scratch, sin, [0.5, 0.5, 0.0]);
        check!(plan_dst5, process_dst5_with_scratch, sin, [1.0, 1.0, 0.5]);
        check!(plan_dst6, process_dst6_with_scratch, sin, [0.5, 1.0, 0.5]);
        check!(plan_dst7, process_dst7_with_scratch, sin, [1.0, 0.5, 0.5]);
        check!(plan_dst8, process_dst8_with_scratch, sin, [0.5, 0.5, -0.5]);
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn related_transforms_share_cached_plans() {
    let mut planner = DctPlanner::<f64>::new();
    for n in [3, 8, 17, 32] {
        let cosine = planner.plan_dct2(n).expect("valid plan");
        assert!(Arc::ptr_eq(
            &cosine,
            &planner.plan_dst3(n).expect("cached plan")
        ));
        let fourth = planner.plan_dct4(n).expect("valid plan");
        assert!(Arc::ptr_eq(
            &fourth,
            &planner.plan_dst4(n).expect("cached plan")
        ));
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn direct_plans_share_only_equal_periods() {
    // The same table can be viewed through different transform traits.
    // Compare the data addresses while ignoring the distinct vtables.
    fn shared<A: ?Sized, B: ?Sized>(a: &Arc<A>, b: &Arc<B>) -> bool {
        core::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
    }

    let mut planner = DctPlanner::<f32>::new();
    for n in [1, 44, 45] {
        let minus = planner.plan_dct5(n).expect("period 2N - 1");
        let plus = planner.plan_dst5(n).expect("period 2N + 1");
        assert!(!shared(&minus, &plus));
        assert!(shared(&minus, &planner.plan_dct6(n).expect("DCT-VI")));
        assert!(shared(&minus, &planner.plan_dst8(n).expect("DST-VIII")));
        assert!(shared(&plus, &planner.plan_dct8(n).expect("DCT-VIII")));
        // Starting at 45 samples the DST-VI/VII pair uses an FFT instead.
        assert_eq!(
            shared(&plus, &planner.plan_dst6(n).expect("DST-VI")),
            n < 45
        );
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn shared_plans_reject_invalid_dimensions() {
    use wavegraph_fft::TransformError;
    fn shareable(_: &(impl Send + Sync)) {}
    let mut planner = DctPlanner::<f64>::new();
    shareable(&planner);
    assert_eq!(
        planner.plan_dct1(1).err(),
        Some(TransformError::InvalidLength)
    );
    assert_eq!(
        planner.plan_dst3(0).err(),
        Some(TransformError::InvalidLength)
    );
    assert_eq!(
        planner.plan_dct4(usize::MAX).err(),
        Some(TransformError::SizeOverflow)
    );
    assert_eq!(
        planner.plan_dst5(usize::MAX).err(),
        Some(TransformError::SizeOverflow)
    );

    let plan = planner.plan_dct2(32).expect("split radix");
    shareable(&plan);
    let mut input = [1.0; 33];
    let mut work = [2.0; 32];
    assert_eq!(
        plan.process_dst2_with_scratch(&mut input, &mut work),
        Err(TransformError::LengthMismatch)
    );
    assert_eq!(
        plan.process_dst3_with_scratch(&mut input[..32], &mut work[..31]),
        Err(TransformError::InsufficientScratch)
    );
    assert_eq!(input, [1.0; 33]);
    assert_eq!(work, [2.0; 32]);
}
