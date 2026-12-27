//! Compare the planner's three processing modes against Bluestein's algorithm
//! with a radix-4 inner FFT on the same seeded input.

#![cfg(feature = "alloc")]

extern crate alloc;

use alloc::sync::Arc;
use num_traits::Float;
use wavegraph_fft::{
    Fft, FftNum, FftPlanner,
    algorithm::{BluesteinsAlgorithm, Radix4},
    num_complex::Complex,
};
use wavegraph_fft::{FftDirection, num_traits::Zero};

use rand::distr::{Distribution, Uniform, uniform::SampleUniform};
use rand::{SeedableRng, rngs::StdRng};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;

// Seed both sample types deterministically so failures are reproducible.
const RNG_SEED: [u8; 32] = [
    1, 9, 1, 0, 1, 1, 4, 3, 1, 4, 9, 8, 4, 1, 4, 8, 2, 8, 1, 2, 2, 2, 6, 1, 2, 3, 4, 5, 6, 7, 8, 9,
];

/// Measure the mean absolute error across a nonempty test signal.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Test inputs use f32 or f64, and the sample count is positive."
)]
fn compare_vectors<T: FftNum + Float>(vec1: &[Complex<T>], vec2: &[Complex<T>]) -> bool {
    assert_eq!(vec1.len(), vec2.len());
    assert!(!vec1.is_empty());
    let mut error = T::zero();
    for (&a, &b) in vec1.iter().zip(vec2.iter()) {
        error = error + (a - b).norm();
    }
    let len = T::from_usize(vec1.len()).expect("test lengths fit in both sample types");
    let tolerance = T::from_f32(0.1).expect("both sample types support the tolerance");
    error / len < tolerance
}

fn fft_matches_control<T: FftNum + Float>(
    control: Arc<dyn Fft<T> + Send + Sync>,
    input: &[Complex<T>],
) -> bool {
    let mut control_input = input.to_vec();

    let mut planner = FftPlanner::new();
    let fft = planner
        .plan_fft(control.len(), control.fft_direction())
        .expect("valid transform");
    assert_eq!(
        fft.len(),
        control.len(),
        "FftPlanner created FFT of wrong length"
    );
    assert_eq!(
        fft.fft_direction(),
        control.fft_direction(),
        "FftPlanner created FFT of wrong direction"
    );

    let scratch_max = control
        .get_inplace_scratch_len()
        .max(fft.get_inplace_scratch_len())
        .max(fft.get_outofplace_scratch_len())
        .max(fft.get_immutable_scratch_len());
    let mut scratch = vec![Zero::zero(); scratch_max];

    control
        .process_with_scratch(&mut control_input, &mut scratch)
        .expect("valid transform dimensions");

    let mut test_output_inplace = input.to_vec();
    fft.process_with_scratch(&mut test_output_inplace, &mut scratch)
        .expect("valid transform dimensions");

    let mut input_oop = input.to_vec();
    let mut test_output_oop = input.to_vec();
    fft.process_outofplace_with_scratch(&mut input_oop, &mut test_output_oop, &mut scratch)
        .expect("valid transform dimensions");

    let mut test_output_immut = input.to_vec();
    fft.process_immutable_with_scratch(input, &mut test_output_immut, &mut scratch)
        .expect("valid transform dimensions");

    compare_vectors(&control_input, &test_output_inplace)
        && compare_vectors(&control_input, &test_output_oop)
        && compare_vectors(&control_input, &test_output_immut)
}

fn random_signal<T: FftNum + SampleUniform>(length: usize) -> Vec<Complex<T>> {
    let mut sig = Vec::with_capacity(length);
    let high = T::from_f64(10.0).expect("both sample types can represent 10");
    let dist = Uniform::new(T::zero(), high).expect("the sampling range 0..10 is nonempty");
    let mut rng: StdRng = SeedableRng::from_seed(RNG_SEED);
    for _ in 0..length {
        sig.push(Complex {
            re: dist.sample(&mut rng),
            im: dist.sample(&mut rng),
        });
    }
    sig
}

// A cache that makes setup for integration tests faster
struct ControlCache<T: FftNum> {
    fft_cache: Vec<Arc<dyn Fft<T> + Send + Sync>>,
}
impl<T: FftNum> ControlCache<T> {
    // The convolution for an n-point DFT spans shifts -(n-1) through n-1.
    // Round its 2n-1 samples up to a power of two for the radix-4 FFT.
    fn inner_len(len: usize) -> usize {
        len.checked_mul(2)
            .and_then(|twice| twice.checked_sub(1))
            .and_then(usize::checked_next_power_of_two)
            .expect("test lengths are positive and small enough for the convolution")
    }

    fn new(max_outer_len: usize, direction: FftDirection) -> Self {
        let max_inner_len = Self::inner_len(max_outer_len);
        let max_power = max_inner_len.trailing_zeros();

        Self {
            fft_cache: (0..=max_power)
                .map(|i| -> Arc<dyn Fft<T> + Send + Sync> {
                    let len = 1 << i;
                    Arc::new(Radix4::new(len, direction).expect("valid transform"))
                })
                .collect(),
        }
    }

    fn plan_fft(&self, len: usize) -> Arc<dyn Fft<T> + Send + Sync> {
        let inner_fft_len = Self::inner_len(len);
        let inner_fft_index = inner_fft_len.trailing_zeros() as usize;
        let inner_fft = Arc::clone(&self.fft_cache[inner_fft_index]);
        Arc::new(BluesteinsAlgorithm::new(len, inner_fft).expect("valid transform"))
    }
}

const TEST_MAX: usize = 1001;

fn check_plans<T: FftNum + Float + SampleUniform>(direction: FftDirection) {
    let cache = ControlCache::<T>::new(TEST_MAX, direction);
    for len in 1..TEST_MAX {
        let control = cache.plan_fft(len);
        assert_eq!(control.len(), len);
        assert_eq!(control.fft_direction(), direction);

        let signal = random_signal(len);
        assert!(fft_matches_control(control, &signal), "length = {len}");
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_planned_fft_forward_f32() {
    check_plans::<f32>(FftDirection::Forward);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_planned_fft_inverse_f32() {
    check_plans::<f32>(FftDirection::Inverse);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_planned_fft_forward_f64() {
    check_plans::<f64>(FftDirection::Forward);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_planned_fft_inverse_f64() {
    check_plans::<f64>(FftDirection::Inverse);
}
