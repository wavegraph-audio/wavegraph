//! Exercise valid f32 buffers that cannot be accessed through aligned f64 or u64 pointers.
//! Run under Miri with SIMD enabled. Native execution can hide misaligned dereferences.
#![cfg(feature = "alloc")]
#![forbid(unsafe_code)]

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{
    Fft, FftPlanner, FftPlannerAvx, FftPlannerFcma, FftPlannerNeon, FftPlannerSse,
    FftPlannerWasmSimd, num_complex::Complex32,
};

#[repr(C, align(8))]
struct Offset<T> {
    guard: u32,
    data: T,
}

fn offset<T: Copy, const N: usize>(value: T) -> Offset<[T; N]> {
    Offset {
        guard: 7,
        data: [value; N],
    }
}

fn check<const N: usize>(plan: &dyn Fft<f32>) {
    let zero = Complex32::default();
    let impulse = Complex32::new(1.0, -2.0);
    let mut input = offset::<_, N>(zero);
    let mut output = offset::<_, N>(zero);
    input.data[0] = impulse;
    assert_eq!(input.data.as_ptr().addr() % 8, 4);
    assert_eq!(output.data.as_ptr().addr() % 8, 4);

    let mut scratch = vec![zero; plan.get_immutable_scratch_len()];
    plan.process_immutable_with_scratch(&input.data, &mut output.data, &mut scratch)
        .expect("valid transform dimensions");
    assert_eq!(output.data, [impulse; N]);

    // Isolate stores by providing a separately aligned input.
    #[repr(align(8))]
    struct Aligned<T>(T);
    let mut aligned = Aligned(input.data);
    output.data.fill(zero);
    scratch.resize(plan.get_outofplace_scratch_len(), zero);
    plan.process_outofplace_with_scratch(&mut aligned.0, &mut output.data, &mut scratch)
        .expect("valid transform dimensions");
    assert_eq!(output.data, [impulse; N]);

    scratch.resize(plan.get_inplace_scratch_len(), zero);
    plan.process_with_scratch(&mut input.data, &mut scratch)
        .expect("valid transform dimensions");
    assert_eq!(input.data, [impulse; N]);
    assert_eq!((input.guard, output.guard), (7, 7));
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn complex32_needs_only_f32_alignment() {
    // The Miri job explicitly enables both backends. Fail if a dispatch
    // change would silently skip their checks there.
    #[cfg(all(
        miri,
        target_arch = "x86_64",
        feature = "sse",
        target_feature = "sse4.1"
    ))]
    assert!(FftPlannerSse::<f32>::new().is_ok());
    #[cfg(all(
        miri,
        target_arch = "x86_64",
        feature = "avx",
        target_feature = "avx",
        target_feature = "fma"
    ))]
    assert!(FftPlannerAvx::<f32>::new().is_ok());

    if let Ok(mut planner) = FftPlannerSse::new() {
        check::<3>(
            &*planner
                .plan_fft_forward(3)
                .expect("valid transform dimensions"),
        );
        check::<5>(
            &*planner
                .plan_fft_forward(5)
                .expect("valid transform dimensions"),
        );
    }
    if let Ok(mut planner) = FftPlannerAvx::new() {
        check::<5>(
            &*planner
                .plan_fft_forward(5)
                .expect("valid transform dimensions"),
        );
        check::<7>(
            &*planner
                .plan_fft_forward(7)
                .expect("valid transform dimensions"),
        );
        check::<9>(
            &*planner
                .plan_fft_forward(9)
                .expect("valid transform dimensions"),
        );
        check::<11>(
            &*planner
                .plan_fft_forward(11)
                .expect("valid transform dimensions"),
        );
        check::<12>(
            &*planner
                .plan_fft_forward(12)
                .expect("valid transform dimensions"),
        );
    }
    if let Ok(mut planner) = FftPlannerNeon::new() {
        check::<3>(
            &*planner
                .plan_fft_forward(3)
                .expect("valid transform dimensions"),
        );
        check::<5>(
            &*planner
                .plan_fft_forward(5)
                .expect("valid transform dimensions"),
        );
    }
    if let Ok(mut planner) = FftPlannerFcma::new() {
        check::<3>(
            &*planner
                .plan_fft_forward(3)
                .expect("valid transform dimensions"),
        );
    }
    if let Ok(mut planner) = FftPlannerWasmSimd::new() {
        check::<3>(
            &*planner
                .plan_fft_forward(3)
                .expect("valid transform dimensions"),
        );
    }
}

#[cfg(all(target_arch = "x86_64", feature = "avx", feature = "std"))]
#[test]
fn avx2_rader_gathers_from_offset_input() {
    use wavegraph_fft::{FftDirection, algorithm::Dft};

    // Miri's alignment job enables AVX2 and FMA. A native host may lack them.
    let available = std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma");
    #[cfg(miri)]
    assert!(available);
    if !available {
        return;
    }

    // The AVX planner uses Rader's algorithm for 43. Its 42 nonzero
    // indices give ten four-pair gathers and one two-pair tail per pass.
    const N: usize = 43;
    let plan = FftPlannerAvx::<f32>::new()
        .expect("AVX and FMA available")
        .plan_fft_forward(N)
        .expect("valid prime length");

    // An impulse at zero would leave every gathered input identical.
    // Give each pair a distinct value and check the permutation against
    // the direct Fourier sum, which never uses the AVX planner.
    let zero = Complex32::default();
    let mut input = offset::<_, N>(zero);
    for (i, sample) in input.data.iter_mut().enumerate() {
        let i = u8::try_from(i).expect("43 samples");
        *sample = Complex32::new(f32::from(i), f32::from(i % 7));
    }
    let mut expected = input.data;
    Dft::new(N, FftDirection::Forward)
        .expect("valid DFT length")
        .process(&mut expected)
        .expect("one complete transform");

    // Mutable out-of-place execution gathers from this input twice,
    // first with i64 input indices, then with i32 output indices.
    assert_eq!(input.data.as_ptr().addr() % 8, 4);
    let mut output = offset::<_, N>(zero);
    let mut scratch = vec![zero; plan.get_outofplace_scratch_len()];
    plan.process_outofplace_with_scratch(&mut input.data, &mut output.data, &mut scratch)
        .expect("one complete transform");
    assert_eq!((input.guard, output.guard), (7, 7));
    for (k, actual) in output.data.iter().enumerate() {
        assert!((*actual - expected[k]).norm() < 1e-3, "bin {k}");
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn real_inverse_into_offset_samples() {
    let plan = FftPlanner::<f32>::new()
        .plan_fft_real(10)
        .expect("valid length");
    let mut bins = [Complex32::default(); 6];
    bins[0].re = 10.0;
    let mut samples = offset::<_, 10>(0.0_f32);
    assert_eq!(samples.data.as_ptr().addr() % 8, 4);
    let mut scratch = vec![Complex32::default(); plan.get_scratch_len()];
    plan.inverse(&bins, &mut samples.data, &mut scratch)
        .expect("valid transform dimensions");
    assert_eq!(samples.data, [10.0; 10]);
    assert_eq!(samples.guard, 7);
}

/// The two-at-a-time butterfly and its odd tail must accept the same alignment.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn offset_pair_then_single() {
    fn exercise(plan: &dyn Fft<f32>) {
        let zero = Complex32::default();
        let mut input = offset::<_, 15>(zero);
        let mut output = offset::<_, 15>(zero);
        let impulses = [
            Complex32::new(1.0, -2.0),
            Complex32::new(-3.0, 4.0),
            Complex32::new(5.0, 6.0),
        ];
        for (block, impulse) in input.data.as_chunks_mut::<5>().0.iter_mut().zip(impulses) {
            block[0] = impulse;
        }
        assert_eq!(input.data.as_ptr().addr() % 8, 4);
        assert_eq!(output.data.as_ptr().addr() % 8, 4);
        let mut scratch = vec![zero; plan.get_immutable_scratch_len()];
        plan.process_immutable_with_scratch(&input.data, &mut output.data, &mut scratch)
            .expect("valid transform dimensions");
        scratch.resize(plan.get_inplace_scratch_len(), zero);
        plan.process_with_scratch(&mut input.data, &mut scratch)
            .expect("valid transform dimensions");
        for (block, impulse) in output.data.as_chunks::<5>().0.iter().zip(impulses) {
            assert_eq!(*block, [impulse; 5]);
        }
        assert_eq!(input.data, output.data);
        assert_eq!((input.guard, output.guard), (7, 7));
    }
    // Explicitly select SSE even on hosts that prefer AVX.
    if let Ok(mut planner) = FftPlannerSse::new() {
        exercise(
            &*planner
                .plan_fft_forward(5)
                .expect("valid transform dimensions"),
        );
    }
    exercise(
        &*FftPlanner::new()
            .plan_fft_forward(5)
            .expect("valid transform dimensions"),
    );
}
