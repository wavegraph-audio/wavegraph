//! Exercise public errors with real plans, including automatic SIMD selection.
#![forbid(unsafe_code)]

extern crate alloc;
use alloc::rc::Rc;
use core::cell::Cell;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{
    Direction, Fft, FftDirection, ForwardFft, ForwardPlans, Length, RealFft, TransformError,
    algorithm::{Radix2, butterflies::Butterfly1},
    num_complex::Complex32,
};

type Status = Result<(), TransformError>;

// An Rc makes this one-point transform both !Send and !Sync. Compile it
// against the same public interface used by the shareable desktop plans.
struct Local(Rc<Cell<bool>>);

impl Length for Local {
    fn len(&self) -> usize {
        1
    }
}
impl Direction for Local {
    fn fft_direction(&self) -> FftDirection {
        FftDirection::Forward
    }
}
impl Fft<f32> for Local {
    fn get_inplace_scratch_len(&self) -> usize {
        0
    }
    fn get_immutable_scratch_len(&self) -> usize {
        0
    }
    fn get_outofplace_scratch_len(&self) -> usize {
        0
    }

    fn process_with_scratch(&self, _: &mut [Complex32], _: &mut [Complex32]) -> Status {
        self.0.set(true);
        Ok(())
    }
    fn process_immutable_with_scratch(
        &self,
        input: &[Complex32],
        output: &mut [Complex32],
        scratch: &mut [Complex32],
    ) -> Status {
        Butterfly1::<f32>::new(self.fft_direction())
            .process_immutable_with_scratch(input, output, scratch)
    }
    fn process_outofplace_with_scratch(
        &self,
        input: &mut [Complex32],
        output: &mut [Complex32],
        scratch: &mut [Complex32],
    ) -> Status {
        self.process_immutable_with_scratch(input, output, scratch)
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn exclusive_resource_rejects_a_batch_of_singletons() {
    let ran = Rc::new(Cell::new(false));
    let plans = [Local(ran.clone())];
    let mut engine = ForwardPlans::new(&plans, &mut []).expect("identity");
    let mut buffer = [Complex32::default(); 2];
    assert_eq!(
        engine.forward(&mut buffer),
        Err(TransformError::UnsupportedLength)
    );
    assert!(!ran.get());
    engine.forward(&mut buffer[..1]).expect("one block");
    assert!(ran.get());
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn partial_blocks_leave_every_buffer_untouched() {
    let mut roots = [Complex32::default(); 2];
    let radix = Radix2::new(4, FftDirection::Forward, &mut roots).expect("two roots");
    let mut input = [Complex32::new(1., 2.); 5];
    let mut output = [Complex32::new(3., 4.); 5];
    let mut scratch = [Complex32::new(5., 6.); 8];
    let before = (input, output, scratch);
    let partial = Err(TransformError::IncompleteBlock);
    assert_eq!(radix.process(&mut input), partial);
    let identity = Butterfly1::<f32>::new(FftDirection::Forward);
    assert_eq!(
        identity.process_immutable_with_scratch(&input, &mut output[..4], &mut scratch),
        Err(TransformError::LengthMismatch)
    );
    #[cfg(feature = "alloc")]
    let shared = wavegraph_fft::FftPlanner::new()
        .plan_fft_forward(4)
        .expect("small plan");
    let plans: &[&dyn Fft<f32>] = &[
        &radix,
        #[cfg(feature = "alloc")]
        shared.as_ref(),
    ];
    for plan in plans {
        assert_eq!(plan.process_with_scratch(&mut input, &mut scratch), partial);
        assert_eq!(
            plan.process_immutable_with_scratch(&input, &mut output, &mut scratch),
            partial
        );
        assert_eq!(
            plan.process_outofplace_with_scratch(&mut input, &mut output, &mut scratch),
            partial
        );
    }
    assert_eq!((input, output, scratch), before);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn real_endpoints_are_required_even_in_place() {
    let mut roots = [Complex32::default(); 4];
    let plan = RealFft::new(8, &mut roots).expect("four roots");
    let mut bins = [Complex32::new(3., 4.); 5];
    let mut samples = [2.; 7];
    let error = Err(TransformError::LengthMismatch);
    assert_eq!(plan.forward(&samples, &mut bins, &mut []), error);
    assert_eq!(plan.inverse(&bins, &mut samples, &mut []), error);
    assert_eq!(plan.forward_packed(&mut bins[..4], &mut []), error);
    assert_eq!(plan.inverse_packed(&mut bins[..4], &mut []), error);
    assert_eq!(bins, [Complex32::new(3., 4.); 5]);
    assert_eq!(samples, [2.; 7]);
}

#[cfg(feature = "alloc")]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn plan_boundaries() {
    use wavegraph_fft::{
        FftPlanner, RealFftError,
        algorithm::{
            BluesteinsAlgorithm, GoodThomasAlgorithm, MixedRadix, RadersAlgorithm, Radix3, Radix4,
        },
    };
    let mut planner = FftPlanner::<f32>::new();
    let plan = planner.plan_fft_forward(4).expect("four points");
    let inverse = planner.plan_fft_inverse(4).expect("four points");
    let one = planner.plan_fft_forward(1).expect("identity");
    assert_eq!(
        planner.plan_fft_forward(usize::MAX).err(),
        Some(TransformError::SizeOverflow)
    );
    assert_eq!(
        planner.plan_fft_real(usize::MAX - 1).err(),
        Some(RealFftError::SizeOverflow)
    );
    assert_eq!(
        Radix4::new_with_base(u32::MAX, plan.clone()).err(),
        Some(TransformError::SizeOverflow)
    );
    assert_eq!(
        Radix3::<f32>::new(0, FftDirection::Forward).err(),
        Some(TransformError::InvalidLength)
    );
    assert_eq!(
        RadersAlgorithm::new(one).err(),
        Some(TransformError::InvalidLength)
    );
    assert_eq!(
        BluesteinsAlgorithm::new(usize::MAX / 2, plan.clone()).err(),
        Some(TransformError::SizeOverflow)
    );
    assert_eq!(
        BluesteinsAlgorithm::new(3, plan.clone()).err(),
        Some(TransformError::LengthMismatch)
    );
    assert_eq!(
        GoodThomasAlgorithm::new(plan.clone(), plan.clone()).err(),
        Some(TransformError::InvalidLength)
    );
    assert_eq!(
        MixedRadix::new(plan, inverse).err(),
        Some(TransformError::InvalidDirection)
    );
}

#[cfg(feature = "alloc")]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn real_workspace_checked_before_packing() {
    // The inner 101-point prime FFT needs workspace on every backend.
    let plan = wavegraph_fft::FftPlanner::<f32>::new()
        .plan_fft_real(202)
        .expect("even length");
    let required = plan.get_scratch_len();
    assert!(required > 0);
    let mut bins = [Complex32::new(5., 6.); 102];
    let mut samples = [3.; 202];
    let mut scratch = alloc::vec![Complex32::new(7., 8.); required.saturating_sub(1)];
    let before = (bins, samples, scratch.clone());
    let error = Err(TransformError::InsufficientScratch);
    assert_eq!(plan.forward(&samples, &mut bins, &mut scratch), error);
    assert_eq!(plan.inverse(&bins, &mut samples, &mut scratch), error);
    assert_eq!(plan.forward_packed(&mut bins, &mut scratch), error);
    assert_eq!(plan.inverse_packed(&mut bins, &mut scratch), error);
    assert_eq!((bins, samples, scratch), before);
}

#[cfg(feature = "alloc")]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn convolution_scale_must_fit_the_sample_type() {
    use alloc::sync::Arc;
    use wavegraph_fft::algorithm::{BluesteinsAlgorithm, Dft, RadersAlgorithm};

    // A narrow integer can implement FftNum but cannot represent the
    // convolution length used to calculate the reciprocal gain.
    let plan = |n| Arc::new(Dft::<i8>::new(n, FftDirection::Forward).expect("small DFT"));
    let error = Some(TransformError::UnsupportedLength);
    assert_eq!(BluesteinsAlgorithm::new(64, plan(128)).err(), error);
    assert_eq!(RadersAlgorithm::new(plan(130)).err(), error);
}
