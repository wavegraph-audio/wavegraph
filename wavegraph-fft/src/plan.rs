use alloc::{boxed::Box, sync::Arc};
use num_integer::gcd;

use crate::FftPlannerWasmSimd;
use crate::common::RadixFactor;
use crate::fft_cache::{FftCache, PlanMap};
use crate::{FftDirection, common::FftNum};

use crate::algorithm::butterflies::*;
use crate::algorithm::*;

use crate::FftPlannerAvx;
use crate::FftPlannerFcma;
use crate::FftPlannerNeon;
use crate::FftPlannerSse;

use crate::math_utils::{PrimeFactors, split_cross_len};

// Real and disabled SIMD planners have the same public type on every target.
// Show the backend and sample type without traversing the cached FFTs.
macro_rules! debug_planner {
    ($planner:ident) => {
        impl<T: FftNum> core::fmt::Debug for $planner<T> {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct(stringify!($planner))
                    .field("sample", &core::any::type_name::<T>())
                    .finish_non_exhaustive()
            }
        }
    };
}

debug_planner!(FftPlannerScalar);
debug_planner!(FftPlannerAvx);
debug_planner!(FftPlannerSse);
debug_planner!(FftPlannerFcma);
debug_planner!(FftPlannerNeon);
debug_planner!(FftPlannerWasmSimd);

#[derive(Debug)]
enum ChosenFftPlanner<T: FftNum> {
    Scalar(FftPlannerScalar<T>),
    Avx(FftPlannerAvx<T>),
    Sse(FftPlannerSse<T>),
    Fcma(FftPlannerFcma<T>),
    Neon(FftPlannerNeon<T>),
    WasmSimd(FftPlannerWasmSimd<T>),
}

/// Selects and initializes an FFT algorithm for the requested length and direction.
///
/// # Reuse scratch space
///
/// Use one planner to build the transforms before audio starts. A
/// plan owns its tables and can outlive the planner. [`crate::Fft::process`] makes
/// its own scratch buffer. For repeated transforms, ask each plan how many
/// complex values it needs and call [`crate::Fft::process_with_scratch`] instead.
///
/// ```
/// use wavegraph_fft::{FftPlanner, num_complex::Complex};
///
/// const N: usize = 1024;
/// let mut planner = FftPlanner::<f32>::new();
/// let forward = planner.plan_fft_forward(N).expect("valid transform dimensions");
/// let inverse = planner.plan_fft_inverse(N).expect("valid transform dimensions");
///
/// // The plans run one at a time, so a single scratch buffer can serve
/// // both. The lengths count complex values, even for a real input signal.
/// let len = forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len());
/// let mut scratch = vec![Complex::default(); len];
///
/// // One sine cycle takes four samples, or 12 kHz at a 48 kHz sample rate.
/// // The block contains N / 4 cycles, so the tone falls in bin N / 4.
/// let cycle = [0.0, 1.0, 0.0, -1.0];
/// let mut block: [_; N] = core::array::from_fn(|i| Complex::new(cycle[i % 4], 0.0));
/// forward.process_with_scratch(&mut block, &mut scratch).expect("valid transform dimensions");
///
/// // A sine is the difference of two complex exponentials divided by 2i.
/// // Each matching exponential sums to N, giving -iN/2 and +iN/2.
/// let k = N / 4;
/// let peak = N as f32 / 2.0;
/// assert!((block[k].im + peak).abs() < 1e-3);
/// assert!((block[N - k].im - peak).abs() < 1e-3);
///
/// // Neither direction applies a scale factor. Divide by N once after
/// // the inverse to get back the original samples.
/// inverse.process_with_scratch(&mut block, &mut scratch).expect("valid transform dimensions");
/// for (i, sample) in block.iter_mut().enumerate() {
///     *sample /= N as f32;
///     assert!((sample.re - cycle[i % 4]).abs() < 1e-5);
///     assert!(sample.im.abs() < 1e-5);
/// }
/// ```
///
/// To write the result to a separate buffer, use
/// [`crate::Fft::process_outofplace_with_scratch`] if the plan may overwrite the
/// input, or [`crate::Fft::process_immutable_with_scratch`] to preserve it. Each
/// operation has its own scratch length query.
///
/// The constructor tries each enabled SIMD planner in order and uses the first
/// one that supports the current CPU. If none is available, it uses scalar FFTs.
///
/// To require a particular instruction set or choose your own fallback, use
/// one of the dedicated planners.
///
///  - [`FftPlannerAvx`](crate::FftPlannerAvx)
///  - [`FftPlannerSse`](crate::FftPlannerSse)
///  - [`FftPlannerFcma`](crate::FftPlannerFcma)
///  - [`FftPlannerNeon`](crate::FftPlannerNeon)
///  - [`FftPlannerWasmSimd`](crate::FftPlannerWasmSimd)
///
/// If you'd prefer to opt out of SIMD algorithms, consider creating a [`FftPlannerScalar`](crate::FftPlannerScalar) instead.
#[derive(Debug)]
pub struct FftPlanner<T: FftNum> {
    chosen_planner: ChosenFftPlanner<T>,
}

impl<T: FftNum> Default for FftPlanner<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: FftNum> FftPlanner<T> {
    /// Creates a new `FftPlanner` instance.
    #[must_use]
    pub fn new() -> Self {
        let chosen_planner = if let Ok(avx_planner) = FftPlannerAvx::new() {
            ChosenFftPlanner::Avx(avx_planner)
        } else if let Ok(sse_planner) = FftPlannerSse::new() {
            ChosenFftPlanner::Sse(sse_planner)
        } else if let Ok(fcma_planner) = FftPlannerFcma::new() {
            ChosenFftPlanner::Fcma(fcma_planner)
        } else if let Ok(neon_planner) = FftPlannerNeon::new() {
            ChosenFftPlanner::Neon(neon_planner)
        } else if let Ok(wasm_simd_planner) = FftPlannerWasmSimd::new() {
            ChosenFftPlanner::WasmSimd(wasm_simd_planner)
        } else {
            ChosenFftPlanner::Scalar(FftPlannerScalar::new())
        };
        Self { chosen_planner }
    }

    /// Returns a `Fft` instance which computes FFTs of size `len`.
    ///
    /// If the provided `direction` is `FftDirection::Forward`, the returned instance will compute forward FFTs. If it's `FftDirection::Inverse`, it will compute inverse FFTs.
    ///
    /// If this is called multiple times, the planner will attempt to re-use internal data between calls, reducing memory usage and FFT initialization time.
    ///
    /// # Errors
    /// Returns an error for an unrepresentable plan size.
    pub fn plan_fft(
        &mut self,
        len: usize,
        direction: FftDirection,
    ) -> Result<crate::SharedFft<T>, crate::TransformError> {
        match &mut self.chosen_planner {
            ChosenFftPlanner::Scalar(scalar_planner) => scalar_planner.plan_fft(len, direction),
            ChosenFftPlanner::Avx(avx_planner) => avx_planner.plan_fft(len, direction),
            ChosenFftPlanner::Sse(sse_planner) => sse_planner.plan_fft(len, direction),
            ChosenFftPlanner::Fcma(fcma_planner) => fcma_planner.plan_fft(len, direction),
            ChosenFftPlanner::Neon(neon_planner) => neon_planner.plan_fft(len, direction),
            ChosenFftPlanner::WasmSimd(wasm_simd_planner) => {
                wasm_simd_planner.plan_fft(len, direction)
            }
        }
    }

    /// Returns a `Fft` instance which computes forward FFTs of size `len`
    ///
    /// If this is called multiple times, the planner will attempt to re-use internal data between calls, reducing memory usage and FFT initialization time.
    ///
    /// # Errors
    /// Returns an error for an unrepresentable plan size.
    pub fn plan_fft_forward(
        &mut self,
        len: usize,
    ) -> Result<crate::SharedFft<T>, crate::TransformError> {
        self.plan_fft(len, FftDirection::Forward)
    }

    /// Returns a `Fft` instance which computes inverse FFTs of size `len`
    ///
    /// If this is called multiple times, the planner will attempt to re-use internal data between calls, reducing memory usage and FFT initialization time.
    ///
    /// # Errors
    /// Returns an error for an unrepresentable plan size.
    pub fn plan_fft_inverse(
        &mut self,
        len: usize,
    ) -> Result<crate::SharedFft<T>, crate::TransformError> {
        self.plan_fft(len, FftDirection::Inverse)
    }
}

const MAX_RADIXN_FACTOR: usize = 7; // The largest butterfly factor that RadixN can handle
const MAX_RADER_PRIME_FACTOR: usize = 23; // don't use Raders if the inner fft length has prime factor larger than this

/// Reserve room for Bluestein padding (strictly below 4N), paired
/// index tables and a second pass of scratch. Bound bytes before any
/// factorization or allocation, even on a narrow target.
pub(crate) fn check_len<T>(len: usize) -> Result<(), crate::TransformError> {
    let padded = len
        .checked_mul(8)
        .ok_or(crate::TransformError::SizeOverflow)?;
    core::alloc::Layout::array::<num_complex::Complex<T>>(padded)
        .and_then(|_| core::alloc::Layout::array::<usize>(padded))
        .map(|_| ())
        .map_err(|_| crate::TransformError::SizeOverflow)
}

/// Return the minimum convolution length for Bluestein's algorithm and
/// the smallest power of two that can hold that convolution.
pub(crate) fn bluestein_bounds(len: usize) -> Result<(usize, usize), crate::TransformError> {
    // The difference of two indices in 0..len ranges from 1 - len to
    // len - 1. The cyclic convolution must keep all 2 * len - 1 lags
    // distinct. Check the padding before using it as a buffer length.
    let minimum = len
        .checked_mul(2)
        .and_then(|twice| twice.checked_sub(1))
        .ok_or(crate::TransformError::SizeOverflow)?;
    let power_of_two = minimum
        .checked_next_power_of_two()
        .ok_or(crate::TransformError::SizeOverflow)?;
    Ok((minimum, power_of_two))
}

/// Pick the shorter of the two candidate sizes used by the scalar,
/// SSE, Neon, FCMA, and WebAssembly planners when both cover the lags.
pub(crate) fn bluestein_len(len: usize) -> usize {
    let (minimum, power_of_two) = bluestein_bounds(len).expect("bounded planner length");

    // A prime length is at least two, so power_of_two is divisible by
    // four. Replace one radix-4 stage with radix 3 to shorten the FFT
    // by a quarter. Subtraction leaves the result within the same bound.
    let shorter = power_of_two
        .checked_sub(power_of_two / 4)
        .expect("one quarter fits in the whole");
    if shorter >= minimum {
        shorter
    } else {
        power_of_two
    }
}

/// A Recipe is a structure that describes the design of a FFT, without actually creating it.
/// It is used as a middle step in the planning process.
#[derive(Debug, PartialEq, Clone)]
pub(crate) enum Recipe {
    Dft(usize),
    MixedRadix {
        left_fft: Arc<Recipe>,
        right_fft: Arc<Recipe>,
    },
    #[allow(dead_code)]
    GoodThomasAlgorithm {
        left_fft: Arc<Recipe>,
        right_fft: Arc<Recipe>,
    },
    MixedRadixSmall {
        left_fft: Arc<Recipe>,
        right_fft: Arc<Recipe>,
    },
    GoodThomasAlgorithmSmall {
        left_fft: Arc<Recipe>,
        right_fft: Arc<Recipe>,
    },
    RadersAlgorithm {
        inner_fft: Arc<Recipe>,
    },
    BluesteinsAlgorithm {
        len: usize,
        inner_fft: Arc<Recipe>,
    },
    RadixN {
        factors: Box<[RadixFactor]>,
        base_fft: Arc<Recipe>,
    },
    Radix4 {
        k: u32,
        base_fft: Arc<Recipe>,
    },
    Butterfly2,
    Butterfly3,
    Butterfly4,
    Butterfly5,
    Butterfly6,
    Butterfly7,
    Butterfly8,
    Butterfly9,
    Butterfly11,
    Butterfly12,
    Butterfly13,
    Butterfly16,
    Butterfly17,
    Butterfly19,
    Butterfly23,
    Butterfly24,
    Butterfly27,
    Butterfly29,
    Butterfly31,
    Butterfly32,
}

impl Recipe {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Recombining the decomposition recovers the requested usize length. Rader uses a subtransform of length N - 1."
    )]
    pub fn len(&self) -> usize {
        match self {
            Recipe::Dft(length) => *length,
            Recipe::RadixN { factors, base_fft } => {
                base_fft.len() * factors.iter().map(|f| f.radix()).product::<usize>()
            }
            Recipe::Radix4 { k, base_fft } => base_fft.len() * (1 << (k * 2)),
            Recipe::Butterfly2 => 2,
            Recipe::Butterfly3 => 3,
            Recipe::Butterfly4 => 4,
            Recipe::Butterfly5 => 5,
            Recipe::Butterfly6 => 6,
            Recipe::Butterfly7 => 7,
            Recipe::Butterfly8 => 8,
            Recipe::Butterfly9 => 9,
            Recipe::Butterfly11 => 11,
            Recipe::Butterfly12 => 12,
            Recipe::Butterfly13 => 13,
            Recipe::Butterfly16 => 16,
            Recipe::Butterfly17 => 17,
            Recipe::Butterfly19 => 19,
            Recipe::Butterfly23 => 23,
            Recipe::Butterfly24 => 24,
            Recipe::Butterfly27 => 27,
            Recipe::Butterfly29 => 29,
            Recipe::Butterfly31 => 31,
            Recipe::Butterfly32 => 32,
            Recipe::MixedRadix {
                left_fft,
                right_fft,
            } => left_fft.len() * right_fft.len(),
            Recipe::GoodThomasAlgorithm {
                left_fft,
                right_fft,
            } => left_fft.len() * right_fft.len(),
            Recipe::MixedRadixSmall {
                left_fft,
                right_fft,
            } => left_fft.len() * right_fft.len(),
            Recipe::GoodThomasAlgorithmSmall {
                left_fft,
                right_fft,
            } => left_fft.len() * right_fft.len(),
            Recipe::RadersAlgorithm { inner_fft } => inner_fft.len() + 1,
            Recipe::BluesteinsAlgorithm { len, .. } => *len,
        }
    }
}

/// Selects and initializes scalar FFT algorithms for the requested length and direction.
///
/// Use this planner to disable the SIMD algorithms available through [`FftPlanner`].
///
/// ~~~
/// // Perform a forward FFT of size 1234
/// use std::sync::Arc;
/// use wavegraph_fft::{FftPlannerScalar, num_complex::Complex};
///
/// let mut planner = FftPlannerScalar::new();
/// let fft = planner.plan_fft_forward(1234).expect("valid transform dimensions");
///
/// let mut buffer = vec![Complex{ re: 0.0f32, im: 0.0f32 }; 1234];
/// fft.process(&mut buffer).expect("valid transform dimensions");
///
/// // The FFT instance returned by the planner has the type `crate::SharedFft<T>`,
/// // where T is the numeric type, ie f32 or f64, so it's cheap to clone
/// let fft_clone = Arc::clone(&fft);
/// ~~~
///
/// Reuse the same planner to share cached data across transforms. Each plan
/// owns its data through an [`Arc`], so it remains valid after you drop the planner.
pub struct FftPlannerScalar<T: FftNum> {
    algorithm_cache: FftCache<T>,
    recipe_cache: PlanMap<usize, Arc<Recipe>>,
}

impl<T: FftNum> Default for FftPlannerScalar<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: FftNum> FftPlannerScalar<T> {
    /// Creates a new `FftPlannerScalar` instance.
    #[must_use]
    pub fn new() -> Self {
        Self {
            algorithm_cache: FftCache::new(),
            recipe_cache: PlanMap::new(),
        }
    }

    /// Returns a `Fft` instance which computes FFTs of size `len`.
    ///
    /// If the provided `direction` is `FftDirection::Forward`, the returned instance will compute forward FFTs. If it's `FftDirection::Inverse`, it will compute inverse FFTs.
    ///
    /// If this is called multiple times, the planner will attempt to re-use internal data between calls, reducing memory usage and FFT initialization time.
    ///
    /// # Errors
    /// Returns an error for an unrepresentable plan size.
    pub fn plan_fft(
        &mut self,
        len: usize,
        direction: FftDirection,
    ) -> Result<crate::SharedFft<T>, crate::TransformError> {
        check_len::<T>(len)?;
        // Step 1: Create a "recipe" for this FFT, which will tell us exactly which combination of algorithms to use
        let recipe = self.design_fft_for_len(len);

        // Step 2: Use our recipe to construct a Fft trait object
        self.build_fft(&recipe, direction)
    }

    /// Returns a `Fft` instance which computes forward FFTs of size `len`
    ///
    /// If this is called multiple times, the planner will attempt to re-use internal data between calls, reducing memory usage and FFT initialization time.
    ///
    /// # Errors
    /// Returns an error for an unrepresentable plan size.
    pub fn plan_fft_forward(
        &mut self,
        len: usize,
    ) -> Result<crate::SharedFft<T>, crate::TransformError> {
        self.plan_fft(len, FftDirection::Forward)
    }

    /// Returns a `Fft` instance which computes inverse FFTs of size `len`
    ///
    /// If this is called multiple times, the planner will attempt to re-use internal data between calls, reducing memory usage and FFT initialization time.
    ///
    /// # Errors
    /// Returns an error for an unrepresentable plan size.
    pub fn plan_fft_inverse(
        &mut self,
        len: usize,
    ) -> Result<crate::SharedFft<T>, crate::TransformError> {
        self.plan_fft(len, FftDirection::Inverse)
    }

    // Make a recipe for a length
    fn design_fft_for_len(&mut self, len: usize) -> Arc<Recipe> {
        if len < 2 {
            Arc::new(Recipe::Dft(len))
        } else if let Some(recipe) = self.recipe_cache.get(&len) {
            Arc::clone(recipe)
        } else {
            let factors = PrimeFactors::compute(len);
            let recipe = self.design_fft_with_factors(len, factors);
            self.recipe_cache.insert(len, Arc::clone(&recipe));
            recipe
        }
    }

    // Create the fft from a recipe, take from cache if possible
    fn build_fft(
        &mut self,
        recipe: &Recipe,
        direction: FftDirection,
    ) -> Result<crate::SharedFft<T>, crate::TransformError> {
        let len = recipe.len();
        match self.algorithm_cache.get(len, direction) {
            Some(instance) => Ok(instance),
            _ => {
                let fft = self.build_new_fft(recipe, direction)?;
                self.algorithm_cache.insert(&fft);
                Ok(fft)
            }
        }
    }

    // Create a new fft from a recipe
    fn build_new_fft(
        &mut self,
        recipe: &Recipe,
        direction: FftDirection,
    ) -> Result<crate::SharedFft<T>, crate::TransformError> {
        Ok(match recipe {
            Recipe::Dft(len) => Arc::new(Dft::new(*len, direction)?),
            Recipe::RadixN { factors, base_fft } => {
                let base_fft = self.build_fft(base_fft, direction)?;
                Arc::new(RadixN::new(factors, base_fft))
            }
            Recipe::Radix4 { k, base_fft } => {
                let base_fft = self.build_fft(base_fft, direction)?;
                Arc::new(Radix4::new_with_base(*k, base_fft)?)
            }
            Recipe::Butterfly2 => Arc::new(Butterfly2::new(direction)),
            Recipe::Butterfly3 => Arc::new(Butterfly3::new(direction)),
            Recipe::Butterfly4 => Arc::new(Butterfly4::new(direction)),
            Recipe::Butterfly5 => Arc::new(Butterfly5::new(direction)),
            Recipe::Butterfly6 => Arc::new(Butterfly6::new(direction)),
            Recipe::Butterfly7 => Arc::new(Butterfly7::new(direction)),
            Recipe::Butterfly8 => Arc::new(Butterfly8::new(direction)),
            Recipe::Butterfly9 => Arc::new(Butterfly9::new(direction)),
            Recipe::Butterfly11 => Arc::new(Butterfly11::new(direction)),
            Recipe::Butterfly12 => Arc::new(Butterfly12::new(direction)),
            Recipe::Butterfly13 => Arc::new(Butterfly13::new(direction)),
            Recipe::Butterfly16 => Arc::new(Butterfly16::new(direction)),
            Recipe::Butterfly17 => Arc::new(Butterfly17::new(direction)),
            Recipe::Butterfly19 => Arc::new(Butterfly19::new(direction)),
            Recipe::Butterfly23 => Arc::new(Butterfly23::new(direction)),
            Recipe::Butterfly24 => Arc::new(Butterfly24::new(direction)),
            Recipe::Butterfly27 => Arc::new(Butterfly27::new(direction)),
            Recipe::Butterfly29 => Arc::new(Butterfly29::new(direction)),
            Recipe::Butterfly31 => Arc::new(Butterfly31::new(direction)),
            Recipe::Butterfly32 => Arc::new(Butterfly32::new(direction)),
            Recipe::MixedRadix {
                left_fft,
                right_fft,
            } => {
                let left_fft = self.build_fft(left_fft, direction)?;
                let right_fft = self.build_fft(right_fft, direction)?;
                Arc::new(MixedRadix::new(left_fft, right_fft)?)
            }
            Recipe::GoodThomasAlgorithm {
                left_fft,
                right_fft,
            } => {
                let left_fft = self.build_fft(left_fft, direction)?;
                let right_fft = self.build_fft(right_fft, direction)?;
                Arc::new(GoodThomasAlgorithm::new(left_fft, right_fft)?)
            }
            Recipe::MixedRadixSmall {
                left_fft,
                right_fft,
            } => {
                let left_fft = self.build_fft(left_fft, direction)?;
                let right_fft = self.build_fft(right_fft, direction)?;
                Arc::new(MixedRadixSmall::new(left_fft, right_fft)?)
            }
            Recipe::GoodThomasAlgorithmSmall {
                left_fft,
                right_fft,
            } => {
                let left_fft = self.build_fft(left_fft, direction)?;
                let right_fft = self.build_fft(right_fft, direction)?;
                Arc::new(GoodThomasAlgorithmSmall::new(left_fft, right_fft)?)
            }
            Recipe::RadersAlgorithm { inner_fft } => {
                let inner_fft = self.build_fft(inner_fft, direction)?;
                Arc::new(RadersAlgorithm::new(inner_fft)?)
            }
            Recipe::BluesteinsAlgorithm { len, inner_fft } => {
                let inner_fft = self.build_fft(inner_fft, direction)?;
                Arc::new(BluesteinsAlgorithm::new(*len, inner_fft)?)
            }
        })
    }

    fn design_fft_with_factors(&mut self, len: usize, factors: PrimeFactors) -> Arc<Recipe> {
        if let Some(fft_instance) = self.design_butterfly_algorithm(len) {
            fft_instance
        } else if factors.is_prime() {
            self.design_prime(len)
        } else if let Some(butterfly_product) = self.design_butterfly_product(len) {
            butterfly_product
        } else if factors.has_factors_leq(MAX_RADIXN_FACTOR) {
            self.design_radixn(factors)
        } else {
            let (left_factors, right_factors) = factors.partition_factors();
            self.design_mixed_radix(left_factors, right_factors)
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Every butterfly length is in 2..=32 and the input length is at most 992."
    )]
    fn design_butterfly_product(&mut self, len: usize) -> Option<Arc<Recipe>> {
        // The two largest different butterflies give 31 * 32 = 992.
        // The only larger pair, 32 * 32, uses the power-of-two path.
        if len > 992 || len.is_power_of_two() {
            return None;
        }

        // For each factor pair a * b = len with a <= b, a^2 <= len.
        // Searching through floor(sqrt(len)) includes the square case once.
        let limit = len.isqrt();
        let butterflies = [
            2, 3, 4, 5, 6, 7, 8, 9, 11, 13, 16, 17, 19, 23, 24, 27, 29, 31, 32,
        ];

        // For fixed product, (a + b)^2 = (a - b)^2 + 4 * len. The smallest
        // sum therefore gives the most balanced pair of available butterflies.
        let mut min_sum = usize::MAX;
        let mut found_butterflies = None;
        for left in butterflies.iter().take_while(|n| **n <= limit) {
            let right = len / left;
            if left * right == len && butterflies.contains(&right) {
                let sum = left + right;
                if sum < min_sum {
                    min_sum = sum;
                    found_butterflies = Some((*left, right))
                }
            }
        }

        // if we found a valid pair of butterflies, construct a recipe for them
        found_butterflies.map(|(left_len, right_len)| {
            let left_fft = self.design_fft_for_len(left_len);
            let right_fft = self.design_fft_for_len(right_len);

            if gcd(left_len, right_len) == 1 {
                Arc::new(Recipe::GoodThomasAlgorithmSmall {
                    left_fft,
                    right_fft,
                })
            } else {
                Arc::new(Recipe::MixedRadixSmall {
                    left_fft,
                    right_fft,
                })
            }
        })
    }

    fn design_mixed_radix(
        &mut self,
        left_factors: PrimeFactors,
        right_factors: PrimeFactors,
    ) -> Arc<Recipe> {
        let left_len = left_factors.get_product();
        let right_len = right_factors.get_product();

        //neither size is a butterfly, so go with the normal algorithm
        let left_fft = self.design_fft_with_factors(left_len, left_factors);
        let right_fft = self.design_fft_with_factors(right_len, right_factors);

        //if both left_len and right_len are small, use algorithms optimized for small FFTs
        if left_len < 31 && right_len < 31 {
            // for small FFTs, if gcd is 1, good-thomas is faster
            if gcd(left_len, right_len) == 1 {
                Arc::new(Recipe::GoodThomasAlgorithmSmall {
                    left_fft,
                    right_fft,
                })
            } else {
                Arc::new(Recipe::MixedRadixSmall {
                    left_fft,
                    right_fft,
                })
            }
        } else {
            Arc::new(Recipe::MixedRadix {
                left_fft,
                right_fft,
            })
        }
    }

    fn design_radixn(&mut self, factors: PrimeFactors) -> Arc<Recipe> {
        let p2 = factors.get_power_of(2);
        let p3 = factors.get_power_of(3);
        let p5 = factors.get_power_of(5);
        let p7 = factors.get_power_of(7);

        let base_len: usize = if factors.has_factors_gt(MAX_RADIXN_FACTOR) {
            // If we have factors larger than RadixN can handle, we *must* use the product of those factors as our base
            factors.product_above(MAX_RADIXN_FACTOR)
        } else if p7 == 0 && p5 == 0 && p3 < 2 {
            // here we handle pure powers of 2 and 3 times a power of 2 - we want to hand these to radix4, so we need to consume the correct number of factors to leave us with 4^k
            if p3 == 0 {
                // pure power of 2
                assert!(p2 > 5); // butterflies should have caught this
                if p2 % 2 == 1 { 8 } else { 16 }
            } else {
                // 3 times a power of 2
                assert!(p2 > 3); // butterflies should have caught this
                if p2 % 2 == 1 { 24 } else { 12 }
            }
        } else if p2 > 0 && p3 > 0 {
            // we have a mixed bag of 2s and 3s
            // todo: if we have way more 3s than 2s, benchmark using butterfly27 as the base
            let excess_p2 = p2.saturating_sub(p3);
            match excess_p2 {
                0 => 6,
                1 => 12,
                _ => 24,
            }
        } else if p3 > 2 {
            27
        } else if p3 > 1 {
            9
        } else if p7 > 0 {
            7
        } else {
            assert!(p5 > 0);
            5
        };

        // Each candidate base divides the transform length. The quotient
        // gives the remaining stages after the base transform.
        let base_fft = self.design_fft_for_len(base_len);
        let cross_len = factors
            .get_product()
            .checked_div(base_len)
            .expect("positive FFT base length");

        // see if we can use radix4
        let cross_bits = cross_len.trailing_zeros();
        if cross_len.is_power_of_two() && cross_bits.is_multiple_of(2) {
            let k = cross_bits / 2;
            return Arc::new(Recipe::Radix4 { k, base_fft });
        }

        // we weren't able to use radix4, so fall back to RadixN
        // theoretically we could do this with the p2, p3, p5 etc values above, but our choice of base knocked them out of sync
        let factors = split_cross_len(cross_len)
            .expect("Every factor RadixN can't handle should have gone into the base");

        Arc::new(Recipe::RadixN { factors, base_fft })
    }

    // Returns Some(instance) if we have a butterfly available for this size. Returns None if there is no butterfly available for this size
    fn design_butterfly_algorithm(&mut self, len: usize) -> Option<Arc<Recipe>> {
        match len {
            2 => Some(Arc::new(Recipe::Butterfly2)),
            3 => Some(Arc::new(Recipe::Butterfly3)),
            4 => Some(Arc::new(Recipe::Butterfly4)),
            5 => Some(Arc::new(Recipe::Butterfly5)),
            6 => Some(Arc::new(Recipe::Butterfly6)),
            7 => Some(Arc::new(Recipe::Butterfly7)),
            8 => Some(Arc::new(Recipe::Butterfly8)),
            9 => Some(Arc::new(Recipe::Butterfly9)),
            11 => Some(Arc::new(Recipe::Butterfly11)),
            12 => Some(Arc::new(Recipe::Butterfly12)),
            13 => Some(Arc::new(Recipe::Butterfly13)),
            16 => Some(Arc::new(Recipe::Butterfly16)),
            17 => Some(Arc::new(Recipe::Butterfly17)),
            19 => Some(Arc::new(Recipe::Butterfly19)),
            23 => Some(Arc::new(Recipe::Butterfly23)),
            24 => Some(Arc::new(Recipe::Butterfly24)),
            27 => Some(Arc::new(Recipe::Butterfly27)),
            29 => Some(Arc::new(Recipe::Butterfly29)),
            31 => Some(Arc::new(Recipe::Butterfly31)),
            32 => Some(Arc::new(Recipe::Butterfly32)),
            _ => None,
        }
    }

    fn design_prime(&mut self, len: usize) -> Arc<Recipe> {
        let inner_fft_len_rader = len
            .checked_sub(1)
            .expect("a prime FFT has at least two samples");
        let raders_factors = PrimeFactors::compute(inner_fft_len_rader);
        // If any of the prime factors is too large, Rader's gets slow and Bluestein's is the better choice
        if raders_factors
            .get_other_factors()
            .iter()
            .any(|val| val.value > MAX_RADER_PRIME_FACTOR)
        {
            let inner_fft = self.design_fft_for_len(bluestein_len(len));

            Arc::new(Recipe::BluesteinsAlgorithm { len, inner_fft })
        } else {
            let inner_fft = self.design_fft_with_factors(inner_fft_len_rader, raders_factors);
            Arc::new(Recipe::RadersAlgorithm { inner_fft })
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn is_mixedradixsmall(plan: &Recipe) -> bool {
        matches!(plan, Recipe::MixedRadixSmall { .. })
    }

    fn is_goodthomassmall(plan: &Recipe) -> bool {
        matches!(plan, Recipe::GoodThomasAlgorithmSmall { .. })
    }

    fn is_raders(plan: &Recipe) -> bool {
        matches!(plan, Recipe::RadersAlgorithm { .. })
    }

    fn is_bluesteins(plan: &Recipe) -> bool {
        matches!(plan, Recipe::BluesteinsAlgorithm { .. })
    }

    #[test]
    fn test_plan_scalar_trivial() {
        // Length 0 and 1 should use Dft
        let mut planner = FftPlannerScalar::<f64>::new();
        for len in 0..2 {
            let plan = planner.design_fft_for_len(len);
            assert_eq!(*plan, Recipe::Dft(len));
            assert_eq!(plan.len(), len, "Recipe reports wrong length");
        }
    }

    #[test]
    fn test_plan_scalar_largepoweroftwo() {
        // Powers of 2 above 64 should use Radix4
        let mut planner = FftPlannerScalar::<f64>::new();
        for pow in 6..32 {
            let len = 1 << pow;
            let plan = planner.design_fft_for_len(len);
            assert!(matches!(*plan, Recipe::Radix4 { k: _, base_fft: _ }));
            assert_eq!(plan.len(), len, "Recipe reports wrong length");
        }
    }

    #[test]
    fn test_plan_scalar_butterflies() {
        // Check that all butterflies are used
        let mut planner = FftPlannerScalar::<f64>::new();
        assert_eq!(*planner.design_fft_for_len(2), Recipe::Butterfly2);
        assert_eq!(*planner.design_fft_for_len(3), Recipe::Butterfly3);
        assert_eq!(*planner.design_fft_for_len(4), Recipe::Butterfly4);
        assert_eq!(*planner.design_fft_for_len(5), Recipe::Butterfly5);
        assert_eq!(*planner.design_fft_for_len(6), Recipe::Butterfly6);
        assert_eq!(*planner.design_fft_for_len(7), Recipe::Butterfly7);
        assert_eq!(*planner.design_fft_for_len(8), Recipe::Butterfly8);
        assert_eq!(*planner.design_fft_for_len(11), Recipe::Butterfly11);
        assert_eq!(*planner.design_fft_for_len(12), Recipe::Butterfly12);
        assert_eq!(*planner.design_fft_for_len(13), Recipe::Butterfly13);
        assert_eq!(*planner.design_fft_for_len(16), Recipe::Butterfly16);
        assert_eq!(*planner.design_fft_for_len(17), Recipe::Butterfly17);
        assert_eq!(*planner.design_fft_for_len(19), Recipe::Butterfly19);
        assert_eq!(*planner.design_fft_for_len(23), Recipe::Butterfly23);
        assert_eq!(*planner.design_fft_for_len(24), Recipe::Butterfly24);
        assert_eq!(*planner.design_fft_for_len(29), Recipe::Butterfly29);
        assert_eq!(*planner.design_fft_for_len(31), Recipe::Butterfly31);
        assert_eq!(*planner.design_fft_for_len(32), Recipe::Butterfly32);
    }

    #[test]
    fn test_plan_scalar_radixn() {
        // Products of several different small primes should become RadixN
        let mut planner = FftPlannerScalar::<f64>::new();
        for pow2 in 2..5 {
            for pow3 in 2..5 {
                for pow5 in 2..5 {
                    for pow7 in 2..5 {
                        let len = 2usize.pow(pow2)
                            * 3usize.pow(pow3)
                            * 5usize.pow(pow5)
                            * 7usize.pow(pow7);
                        let plan = planner.design_fft_for_len(len);
                        assert!(
                            matches!(
                                *plan,
                                Recipe::RadixN {
                                    factors: _,
                                    base_fft: _
                                }
                            ),
                            "Expected MixedRadix, got {:?}",
                            plan
                        );
                        assert_eq!(plan.len(), len, "Recipe reports wrong length");
                    }
                }
            }
        }
    }

    #[test]
    fn test_plan_scalar_mixedradixsmall() {
        // Products of two "small" butterflies < 31 that have a common divisor >1, and isn't a power of 2 should be MixedRadixSmall
        let mut planner = FftPlannerScalar::<f64>::new();
        for len in [12 * 3, 6 * 27].iter() {
            let plan = planner.design_fft_for_len(*len);
            assert!(
                is_mixedradixsmall(&plan),
                "Expected MixedRadixSmall, got {:?}",
                plan
            );
            assert_eq!(plan.len(), *len, "Recipe reports wrong length");
        }
    }

    #[test]
    fn test_plan_scalar_goodthomasbutterfly() {
        let mut planner = FftPlannerScalar::<f64>::new();
        for len in [3 * 5, 3 * 7, 5 * 7, 11 * 13].iter() {
            let plan = planner.design_fft_for_len(*len);
            assert!(
                is_goodthomassmall(&plan),
                "Expected GoodThomasAlgorithmSmall, got {:?}",
                plan
            );
            assert_eq!(plan.len(), *len, "Recipe reports wrong length");
        }
    }

    #[test]
    fn bluestein_padding_covers_every_lag() {
        // Both primes round up to 256. The shorter length 192 holds all
        // 177 lags for 89 points but would lose one of the 193 for 97.
        assert_eq!(
            bluestein_bounds(89).expect("bounded planner length"),
            (177, 256)
        );
        assert_eq!(bluestein_len(89), 192);
        assert_eq!(
            bluestein_bounds(97).expect("bounded planner length"),
            (193, 256)
        );
        assert_eq!(bluestein_len(97), 256);
    }

    #[test]
    fn test_plan_scalar_bluestein_vs_rader() {
        let difficultprimes: [usize; 11] = [59, 83, 107, 149, 167, 173, 179, 359, 719, 1439, 2879];
        let easyprimes: [usize; 24] = [
            53, 61, 67, 71, 73, 79, 89, 97, 101, 103, 109, 113, 127, 131, 137, 139, 151, 157, 163,
            181, 191, 193, 197, 199,
        ];

        let mut planner = FftPlannerScalar::<f64>::new();
        for len in difficultprimes.iter() {
            let plan = planner.design_fft_for_len(*len);
            assert!(
                is_bluesteins(&plan),
                "Expected BluesteinsAlgorithm, got {:?}",
                plan
            );
            assert_eq!(plan.len(), *len, "Recipe reports wrong length");
        }
        for len in easyprimes.iter() {
            let plan = planner.design_fft_for_len(*len);
            assert!(is_raders(&plan), "Expected RadersAlgorithm, got {:?}", plan);
            assert_eq!(plan.len(), *len, "Recipe reports wrong length");
        }
    }

    #[test]
    fn test_scalar_fft_cache() {
        {
            // Check that FFTs are reused if they're both forward
            let mut planner = FftPlannerScalar::<f64>::new();
            let fft_a = planner
                .plan_fft(1234, FftDirection::Forward)
                .expect("valid transform");
            let fft_b = planner
                .plan_fft(1234, FftDirection::Forward)
                .expect("valid transform");
            assert!(Arc::ptr_eq(&fft_a, &fft_b), "Existing fft was not reused");
        }
        {
            // Check that FFTs are reused if they're both inverse
            let mut planner = FftPlannerScalar::<f64>::new();
            let fft_a = planner
                .plan_fft(1234, FftDirection::Inverse)
                .expect("valid transform");
            let fft_b = planner
                .plan_fft(1234, FftDirection::Inverse)
                .expect("valid transform");
            assert!(Arc::ptr_eq(&fft_a, &fft_b), "Existing fft was not reused");
        }
        {
            // Forward and inverse transforms of the same length need separate plans.
            let mut planner = FftPlannerScalar::<f64>::new();
            let fft_a = planner
                .plan_fft(1234, FftDirection::Forward)
                .expect("valid transform");
            let fft_b = planner
                .plan_fft(1234, FftDirection::Inverse)
                .expect("valid transform");
            assert!(
                !Arc::ptr_eq(&fft_a, &fft_b),
                "Existing fft was reused, even though directions don't match"
            );
        }
    }

    #[test]
    fn test_scalar_recipe_cache() {
        // Check that all butterflies are used
        let mut planner = FftPlannerScalar::<f64>::new();
        let fft_a = planner.design_fft_for_len(1234);
        let fft_b = planner.design_fft_for_len(1234);
        assert!(
            Arc::ptr_eq(&fft_a, &fft_b),
            "Existing recipe was not reused"
        );
    }

    // We don't need to actually compute anything for a FFT size of zero, but we do need to verify that it doesn't explode
    #[test]
    fn test_plan_zero_scalar() {
        let mut planner32 = FftPlannerScalar::<f32>::new();
        let fft_zero32 = planner32
            .plan_fft_forward(0)
            .expect("valid transform dimensions");
        fft_zero32
            .process(&mut [])
            .expect("valid transform dimensions");

        let mut planner64 = FftPlannerScalar::<f64>::new();
        let fft_zero64 = planner64
            .plan_fft_forward(0)
            .expect("valid transform dimensions");
        fft_zero64
            .process(&mut [])
            .expect("valid transform dimensions");
    }

    // This test is not designed to be run, only to compile.
    // We cannot make it #[test] since there is a generic parameter.
    #[allow(dead_code)]
    fn test_impl_fft_planner_send<T: FftNum>() {
        fn shared<T: Send + Sync>() {}
        shared::<crate::SharedFft<T>>();
        shared::<crate::RealFft<'static, T>>();
        shared::<FftPlanner<T>>();
        shared::<FftPlannerScalar<T>>();
        shared::<FftPlannerSse<T>>();
        shared::<FftPlannerAvx<T>>();
        shared::<FftPlannerNeon<T>>();
        shared::<FftPlannerFcma<T>>();
        shared::<FftPlannerWasmSimd<T>>();
    }
}
