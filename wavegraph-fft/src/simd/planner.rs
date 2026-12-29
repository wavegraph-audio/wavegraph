//! Transform decomposition shared by the 128-bit SIMD planners.
//!
//! SSE, Neon, FCMA, and WebAssembly choose the same stages for a given
//! length. A recipe describes those stages before we know the direction.
//! The stages use the same algorithms with each backend's vector types.
//! Each planner caches forward and inverse transforms separately.

use alloc::{boxed::Box, sync::Arc};
use num_integer::gcd;

use crate::{
    common::RadixFactor,
    fft_cache::PlanMap,
    math_utils::{PrimeFactors, split_cross_len},
    plan::bluestein_len,
};

/// The largest direct kernel has length 32. The shared prime kernels and
/// the backend's own butterflies must never claim the same length.
pub(crate) struct Butterflies([bool; 33]);

impl Butterflies {
    pub(crate) const fn new(hand: &[usize]) -> Self {
        let mut result = Self([false; 33]);
        result.add(hand);
        result.add(super::prime::LENGTHS);
        result
    }

    const fn add(&mut self, mut lengths: &[usize]) {
        while let [first, rest @ ..] = lengths {
            assert!(*first != 0 && !self.0[*first]);
            self.0[*first] = true;
            lengths = rest;
        }
    }

    fn contains(&self, len: usize) -> bool {
        self.0.get(len) == Some(&true)
    }

    /// For a * b = n with a <= b, the pair closest to square has the
    /// largest a <= sqrt(n). Stop at the first match in descending order.
    /// The length-one identity cannot reduce the problem.
    fn pair(&self, n: usize) -> Option<(usize, usize)> {
        if n > 32 * 32 {
            return None;
        }

        for a in (2..=n.isqrt()).rev() {
            if self.contains(a) && n.is_multiple_of(a) {
                let b = n.checked_div(a)?;
                if self.contains(b) {
                    return Some((a, b));
                }
            }
        }
        None
    }
}

#[derive(Debug)]
pub(crate) enum Recipe {
    Empty,
    Butterfly(usize),
    MixedRadix(Arc<Self>, Arc<Self>),
    MixedRadixSmall(Arc<Self>, Arc<Self>),
    GoodThomasSmall(Arc<Self>, Arc<Self>),
    Rader(Arc<Self>),
    Bluestein {
        len: usize,
        inner: Arc<Self>,
    },
    Radix4 {
        k: u32,
        base: Arc<Self>,
    },
    RadixN {
        factors: Box<[RadixFactor]>,
        base: Arc<Self>,
    },
}

impl Recipe {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Each decomposition reconstructs the original usize length. Rader's convolution has length N - 1."
    )]
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Butterfly(n) | Self::Bluestein { len: n, .. } => *n,
            Self::MixedRadix(a, b) | Self::MixedRadixSmall(a, b) | Self::GoodThomasSmall(a, b) => {
                a.len() * b.len()
            }
            Self::Rader(inner) => inner.len() + 1,
            Self::Radix4 { k, base } => base.len() * (1 << (k * 2)),
            Self::RadixN { factors, base } => {
                base.len() * factors.iter().map(RadixFactor::radix).product::<usize>()
            }
        }
    }
}

pub(crate) struct Recipes {
    butterflies: &'static Butterflies,
    cache: PlanMap<usize, Arc<Recipe>>,
}

impl Recipes {
    pub(crate) fn new(butterflies: &'static Butterflies) -> Self {
        Self {
            butterflies,
            cache: PlanMap::new(),
        }
    }

    pub(crate) fn for_len(&mut self, len: usize) -> Arc<Recipe> {
        if len == 0 {
            return Arc::new(Recipe::Empty);
        }
        if let Some(recipe) = self.cache.get(&len) {
            return Arc::clone(recipe);
        }

        let recipe = self.design(PrimeFactors::compute(len));
        self.cache.insert(len, Arc::clone(&recipe));
        recipe
    }

    fn design(&mut self, factors: PrimeFactors) -> Arc<Recipe> {
        let len = factors.get_product();
        if self.butterflies.contains(len) {
            return Arc::new(Recipe::Butterfly(len));
        }
        if factors.is_prime() {
            return self.prime(len);
        }

        // At least six factors of two leave room for a radix-4 stage
        // above a 16- or 32-point base. Preserve the SIMD crossover at
        // 64, including multiples of 64 with odd factors.
        let twos = factors.get_power_of_two();
        if twos >= 6 {
            if factors.get_other_factors().is_empty() && factors.get_power_of_three() < 2 {
                // Both N and 3*N use a base with the same exponent parity
                // as 2^twos. What remains is exactly 4^k in either case.
                let base = match (factors.get_power_of_three(), twos % 2) {
                    (0, 0) => 16,
                    (0, _) => 32,
                    (_, 0) => 12,
                    _ => 24,
                };
                return self.layers(len, base);
            }
        } else if let Some((a, b)) = self.butterflies.pair(len) {
            return self.mixed(PrimeFactors::compute(a), PrimeFactors::compute(b));
        }

        if factors.has_factors_leq(7) {
            return self.layers(len, Self::base_len(&factors));
        }

        // With no suitable cross layer, split into two shorter FFTs.
        let (left, right) = factors.partition_factors();
        self.mixed(left, right)
    }

    fn base_len(factors: &PrimeFactors) -> usize {
        // The available cross layers support prime factors 2, 3, 5, and
        // 7. The base FFT must absorb every larger prime.
        if factors.has_factors_gt(7) {
            return factors.product_above(7);
        }
        let twos = factors.get_power_of_two();
        let threes = factors.get_power_of_three();
        let fives = factors.get_power_of(5);

        // Prefer a mixed base when both 2 and 3 occur. Each extra factor
        // of two doubles the base until we reach the 24-point kernel.
        if twos > 0 && threes > 0 {
            match twos.saturating_sub(threes) {
                0 => 6,
                1 => 12,
                _ => 24,
            }
        } else if threes > 1 {
            9
        } else if twos > 0 && fives > 0 {
            10
        } else if threes > 0 && fives > 0 {
            15
        } else if factors.get_power_of(7) > 0 {
            7
        } else if fives > 0 {
            5
        } else {
            3
        }
    }

    fn layers(&mut self, len: usize, base_len: usize) -> Arc<Recipe> {
        // Each layer multiplies the length by its radix. When the
        // quotient is 4^k, all k layers use the same radix-4 kernel.
        let base = self.for_len(base_len);
        let cross = len.checked_div(base_len).expect("positive base length");
        let bits = cross.trailing_zeros();
        if cross.is_power_of_two() && bits.is_multiple_of(2) {
            return Arc::new(Recipe::Radix4 { k: bits / 2, base });
        }

        let factors = split_cross_len(cross).expect("the base absorbs all larger primes");
        Arc::new(Recipe::RadixN { factors, base })
    }

    fn mixed(&mut self, a: PrimeFactors, b: PrimeFactors) -> Arc<Recipe> {
        let (m, n) = (a.get_product(), b.get_product());
        let left = self.design(a);
        let right = self.design(b);

        // The small kernels cover up to 32 points per dimension. Coprime
        // dimensions admit a Good-Thomas permutation without twiddles.
        Arc::new(if m > 32 || n > 32 {
            Recipe::MixedRadix(left, right)
        } else if gcd(m, n) == 1 {
            Recipe::GoodThomasSmall(left, right)
        } else {
            Recipe::MixedRadixSmall(left, right)
        })
    }

    fn prime(&mut self, len: usize) -> Arc<Recipe> {
        // Rader uses a convolution of length N - 1. Keep the existing
        // crossover at a largest prime factor of 23. Beyond that a
        // padded Bluestein convolution has cheaper inner transforms.
        let factors = PrimeFactors::compute(len.checked_sub(1).expect("positive prime"));
        if factors.has_factors_gt(23) {
            let inner = self.for_len(bluestein_len(len));
            Arc::new(Recipe::Bluestein { len, inner })
        } else {
            Arc::new(Recipe::Rader(self.design(factors)))
        }
    }
}

// Each backend supplies just its instruction check and the mapping from
// the two sample precisions to concrete kernels. Each plan keeps the
// instruction set witness for its vector type.
macro_rules! simd_planner {
    // Keep a separate test for each case on both the native and Wasm
    // runners. Use the planner's CPU check even for manually enabled tests.
    (@stages $available:expr; $($(#[$attr:meta])* $name:ident => $check:expr),+ $(,)?) => {
        $(
            #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
            #[cfg_attr(not(target_arch = "wasm32"), test)]
            $(#[$attr])*
            fn $name() {
                if $available {
                    $check;
                }
            }
        )+
    };
    (
        $(#[$doc:meta])*
        $name:ident, $available:expr,
        vectors: $v32:ty, $v64:ty,
        butterflies: { $($len:literal => ($f32:ident, $f64:ident)),+ $(,)? }
    ) => {
        use alloc::sync::Arc;
        use core::any::TypeId;
        use crate::{
            FftDirection, FftNum,
            algorithm::{Dft, GoodThomasAlgorithmSmall, MixedRadix, MixedRadixSmall},
            fft_cache::FftCache,
            simd::{
                planner::{Butterflies, Recipe, Recipes},
                simd_bluesteins::SimdBluesteins, simd_raders::SimdRaders,
                simd_radix4::SimdRadix4, simd_radixn::SimdRadixN,
            },
        };

        const BUTTERFLIES: Butterflies = Butterflies::new(&[$($len),+]);

        $(#[$doc])*
        pub struct $name<T: FftNum> {
            recipes: Recipes,
            cache: FftCache<T>,
        }

        impl<T: FftNum> $name<T> {
            /// Creates a planner for this backend.
            ///
            /// # Errors
            ///
            /// Returns `Err(())` if the instructions are unavailable or
            /// the sample type is neither `f32` nor `f64`.
            #[allow(clippy::result_unit_err, reason = "All backends report one unavailable case.")]
            pub fn new() -> Result<Self, ()> {
                // The kernels reinterpret complex samples as vector lanes.
                // Check the type and CPU before constructing any of them.
                let id = TypeId::of::<T>();
                if !($available) || (id != TypeId::of::<f32>() && id != TypeId::of::<f64>()) {
                    return Err(());
                }

                Ok(Self { recipes: Recipes::new(&BUTTERFLIES), cache: FftCache::new() })
            }

            /// Returns the cached plan for this length and direction or builds it once.
            ///
            /// # Errors
            /// Returns an error for an unrepresentable plan size.
            pub fn plan_fft(&mut self, len: usize, direction: FftDirection) -> Result<crate::SharedFft<T>, crate::TransformError> {
                crate::plan::check_len::<T>(len)?;
                let recipe = self.recipes.for_len(len);
                self.build(&recipe, direction)
            }

            /// Plans an unnormalized forward transform.
            ///
            /// # Errors
            /// Returns an error for an unrepresentable plan size.
            pub fn plan_fft_forward(&mut self, len: usize) -> Result<crate::SharedFft<T>, crate::TransformError> {
                self.plan_fft(len, FftDirection::Forward)
            }

            /// Plans an unnormalized inverse transform.
            ///
            /// # Errors
            /// Returns an error for an unrepresentable plan size.
            pub fn plan_fft_inverse(&mut self, len: usize) -> Result<crate::SharedFft<T>, crate::TransformError> {
                self.plan_fft(len, FftDirection::Inverse)
            }

            fn build(&mut self, recipe: &Recipe, dir: FftDirection) -> Result<crate::SharedFft<T>, crate::TransformError> {
                if let Some(fft) = self.cache.get(recipe.len(), dir) {
                    return Ok(fft);
                }

                let single = TypeId::of::<T>() == TypeId::of::<f32>();
                let fft: crate::SharedFft<T> = match recipe {
                    Recipe::Empty => Arc::new(Dft::new(0, dir)?),
                    Recipe::Butterfly(n) => match *n {
                        $($len => if single { Arc::new($f32::new(dir)) } else { Arc::new($f64::new(dir)) },)+
                        // Only prime lengths remain after the handwritten cases.
                        _ if single => crate::simd::prime::plan::<T, $v32>(*n, dir),
                        _ => crate::simd::prime::plan::<T, $v64>(*n, dir),
                    },
                    Recipe::Radix4 { k, base } => {
                        let base = self.build(base, dir)?;
                        if single { Arc::new(SimdRadix4::<$v32, T>::new(*k, base)) }
                        else { Arc::new(SimdRadix4::<$v64, T>::new(*k, base)) }
                    }
                    Recipe::RadixN { factors, base } => {
                        let base = self.build(base, dir)?;
                        if single { Arc::new(SimdRadixN::<$v32, T>::new(factors, base)) }
                        else { Arc::new(SimdRadixN::<$v64, T>::new(factors, base)) }
                    }
                    Recipe::Rader(inner) => {
                        let inner = self.build(inner, dir)?;
                        if single { Arc::new(SimdRaders::<$v32, T>::new(inner)?) }
                        else { Arc::new(SimdRaders::<$v64, T>::new(inner)?) }
                    }
                    Recipe::Bluestein { len, inner } => {
                        let inner = self.build(inner, dir)?;
                        if single { Arc::new(SimdBluesteins::<$v32, T>::new(*len, inner)?) }
                        else { Arc::new(SimdBluesteins::<$v64, T>::new(*len, inner)?) }
                    }
                    Recipe::MixedRadix(a, b) => Arc::new(MixedRadix::new(self.build(a, dir)?, self.build(b, dir)?)?),
                    Recipe::MixedRadixSmall(a, b) => Arc::new(MixedRadixSmall::new(self.build(a, dir)?, self.build(b, dir)?)?),
                    Recipe::GoodThomasSmall(a, b) => Arc::new(GoodThomasAlgorithmSmall::new(self.build(a, dir)?, self.build(b, dir)?)?),
                };
                self.cache.insert(&fft);
                Ok(fft)
            }
        }

        #[cfg(test)]
        mod stage_tests {
            use super::*;
            use crate::simd::{
                planner::tests::{new_bluesteins, new_raders, new_radix4, new_radixn},
                simd_bluesteins::test_bodies as bluesteins, simd_raders::test_bodies as raders,
                simd_radix4::test_bodies as radix4, simd_radixn::test_bodies as radixn,
            };

            // Each f32 vector holds two complex samples. Odd bases exercise
            // the partial columns, while each f64 vector holds one sample.
            const BASES: &[usize] = &[1, 2, 3, 4, 5, 6];
            simd_planner!(@stages $available;
                bluesteins_f32 => bluesteins::inner_lengths::<$v32>(&new_bluesteins::<$v32>),
                bluesteins_f64 => bluesteins::inner_lengths::<$v64>(&new_bluesteins::<$v64>),
                raders_f32 => raders::prime_lengths::<$v32>(&new_raders::<$v32>),
                raders_f64 => raders::prime_lengths::<$v64>(&new_raders::<$v64>),
                radix4_f32 => radix4::factor_pairs::<$v32>(BASES, &new_radix4::<$v32>),
                radix4_f64 => radix4::factor_pairs::<$v64>(BASES, &new_radix4::<$v64>),
                radix4_composite_base => radix4::composite_base::<$v32, $v64>(
                    &new_radix4::<$v32>, &new_radix4::<$v64>,
                ),
                radixn_f32 => radixn::factor_pairs::<$v32>(BASES, &new_radixn::<$v32>),
                radixn_f64 => radixn::factor_pairs::<$v64>(BASES, &new_radixn::<$v64>),
                radixn_composite_base => radixn::composite_base::<$v32, $v64>(
                    &new_radixn::<$v32>, &new_radixn::<$v64>,
                ),
                radixn_large_recipes => radixn::large_recipes::<$v32, $v64>(
                    &new_radixn::<$v32>, &new_radixn::<$v64>,
                ),
                #[ignore]
                radixn_six_layers => radixn::six_layers::<$v32, $v64>(
                    &new_radixn::<$v32>, &new_radixn::<$v64>,
                ),
            );
        }

        #[cfg(test)]
        mod planner_tests {
            use super::*;

            #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
            #[cfg_attr(not(target_arch = "wasm32"), test)]
            fn prime_butterflies_match_dft() {
                use crate::test_utils::check_fft_algorithm;

                if !$available {
                    assert!($name::<f64>::new().is_err());
                    return;
                }
                let mut single = $name::<f32>::new().expect("backend available for kernel tests");
                let mut double = $name::<f64>::new().expect("backend available for kernel tests");
                for &len in crate::simd::prime::LENGTHS {
                    for dir in [FftDirection::Forward, FftDirection::Inverse] {
                        let f32_plan = single.plan_fft(len, dir).expect("valid prime length");
                        let f64_plan = double.plan_fft(len, dir).expect("valid prime length");
                        check_fft_algorithm(f32_plan.as_ref(), len, dir);
                        check_fft_algorithm(f64_plan.as_ref(), len, dir);
                    }
                }
            }

            #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
            #[cfg_attr(not(target_arch = "wasm32"), test)]
            fn recipes_match_the_available_kernels() {
                crate::simd::planner::tests::check_recipes(&BUTTERFLIES);

                if !$available {
                    assert!($name::<f64>::new().is_err());
                    return;
                }
                let mut planner = $name::<f64>::new().expect("backend available for kernel tests");
                for len in [$($len,)*] {
                    assert_eq!(planner.plan_fft_forward(len).expect("valid transform dimensions").len(), len);
                }

                // Direction changes the kernels but preserves the recipe.
                let forward = planner.plan_fft_forward(1234).expect("valid transform dimensions");
                let inverse = planner.plan_fft_inverse(1234).expect("valid transform dimensions");
                assert!(!Arc::ptr_eq(&forward, &inverse));
                assert!(Arc::ptr_eq(&forward, &planner.plan_fft_forward(1234).expect("valid transform dimensions")));
                assert!(Arc::ptr_eq(&inverse, &planner.plan_fft_inverse(1234).expect("valid transform dimensions")));
            }
        }
    };
}

pub(crate) use simd_planner;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        SharedFft,
        simd::{
            simd_bluesteins::SimdBluesteins, simd_raders::SimdRaders, simd_radix4::SimdRadix4,
            simd_radixn::SimdRadixN, simd_vector::SimdVector,
        },
    };

    // Build each stage directly, including decompositions that a particular
    // planner would never choose. The scalar tests use the same test bodies.
    pub(crate) fn new_bluesteins<V: SimdVector + 'static>(
        len: usize,
        inner: SharedFft<V::ScalarType>,
    ) -> SharedFft<V::ScalarType> {
        Arc::new(SimdBluesteins::<V, _>::new(len, inner).expect("valid test plan"))
    }

    pub(crate) fn new_raders<V: SimdVector + 'static>(
        inner: SharedFft<V::ScalarType>,
    ) -> SharedFft<V::ScalarType> {
        Arc::new(SimdRaders::<V, _>::new(inner).expect("valid test plan"))
    }

    pub(crate) fn new_radix4<V: SimdVector + 'static>(
        k: u32,
        base: SharedFft<V::ScalarType>,
    ) -> SharedFft<V::ScalarType> {
        Arc::new(SimdRadix4::<V, _>::new(k, base))
    }

    pub(crate) fn new_radixn<V: SimdVector + 'static>(
        factors: &[RadixFactor],
        base: SharedFft<V::ScalarType>,
    ) -> SharedFft<V::ScalarType> {
        Arc::new(SimdRadixN::<V, _>::new(factors, base))
    }

    pub(crate) fn check_recipes(butterflies: &'static Butterflies) {
        let mut recipes = Recipes::new(butterflies);
        let mut plan = |len| {
            let result = recipes.for_len(len);
            assert_eq!(result.len(), len);
            result
        };
        assert!(matches!(*plan(0), Recipe::Empty));
        assert!(matches!(*plan(1), Recipe::Butterfly(1)));
        assert!(Arc::ptr_eq(&plan(1234), &plan(1234)));

        for n in 2..=32 {
            assert_eq!(
                matches!(*plan(n), Recipe::Butterfly(_)),
                matches!(n, 2..=13 | 15..=17 | 19 | 23 | 24 | 29 | 31 | 32)
            );
        }
        for pow in 6..32 {
            let recipe = plan(1 << pow);
            let expected = if pow % 2 == 0 { 16 } else { 32 };
            assert!(matches!(&*recipe, Recipe::Radix4 { base, .. } if base.len() == expected));
        }
        for (n, expected) in [(192, 12), (384, 24)] {
            assert!(matches!(&*plan(n), Recipe::Radix4 { base, .. } if base.len() == expected));
        }
        assert!(
            matches!(&*plan(20), Recipe::GoodThomasSmall(a, b) if (a.len(), b.len()) == (4, 5))
        );
        // Products of several small primes should use mixed cross layers.
        for a in 2..5 {
            for b in 2..5 {
                for c in 2..5 {
                    for d in 2..5 {
                        let n = [2usize.pow(a), 3usize.pow(b), 5usize.pow(c), 7usize.pow(d)]
                            .into_iter()
                            .product();
                        assert!(matches!(*plan(n), Recipe::RadixN { .. }));
                    }
                }
            }
        }
        for n in [11 * 13 * 17 * 19, 23 * 29 * 31 * 37] {
            assert!(matches!(*plan(n), Recipe::MixedRadix(..)));
        }
        for n in [5 * 20, 12 * 12] {
            assert!(matches!(*plan(n), Recipe::MixedRadixSmall(..)));
        }
        for n in [3 * 7, 5 * 7, 11 * 13, 2 * 29] {
            assert!(matches!(*plan(n), Recipe::GoodThomasSmall(..)));
        }
        for n in [59, 83, 107, 149, 167, 173, 179, 359, 719, 1439, 2879] {
            assert!(matches!(*plan(n), Recipe::Bluestein { .. }));
        }
        for n in [
            53, 61, 67, 71, 73, 79, 89, 97, 101, 103, 109, 113, 127, 131, 137, 139, 151, 157, 163,
            181, 191, 193, 197, 199,
        ] {
            assert!(matches!(*plan(n), Recipe::Rader(_)));
        }
    }
}
