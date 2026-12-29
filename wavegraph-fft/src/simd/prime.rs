//! Short prime DFTs for the 128-bit SIMD backends.
//!
//! For a prime length N = 2H + 1, pair sample j with N - j. In output
//! bin k their phase factors are conjugates because a full turn leaves
//! a complex number unchanged. Write `a = x[j]`, `b = x[N - j]`, and
//! `w = exp(±2πi k j / N) = c + i s` (minus for a forward transform).
//! The pair contributes
//!
//! `a w + b conj(w) = c (a + b) + s i (a - b)`.
//!
//! Bin N - k negates only the sine term. A length-2 butterfly supplies
//! each input sum and difference. A second one recombines the cosine
//! and sine accumulators for each output pair, even for complex inputs.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "N is a prime from 7 to 31, H = N / 2, and all indices are bounded by N"
)]

use alloc::sync::Arc;
use core::any::TypeId;
use num_complex::Complex;

use super::{parallel_fft::ParallelFft, simd_array::SimdComplexArrayMut, simd_vector::SimdVector};
use crate::{
    Direction, Fft, FftDirection, FftNum, Length, SharedFft, TransformError,
    array_utils::{DoubleBuf, workaround_transmute, workaround_transmute_mut},
    fft_helper::{
        fft_helper_immut, fft_helper_immut_unroll2x, fft_helper_inplace,
        fft_helper_inplace_unroll2x,
    },
    twiddles,
};

/// Backends rotate each difference by +i once. FCMA instead folds the
/// rotation into each multiply. The signed sine already encodes direction.
/// All operations require the same CPU features as the vector itself.
pub(crate) trait PrimeVector: SimdVector {
    /// Enter the backend's target-feature function once per batch. Passing
    /// both buffers as arguments lets the caller tail-call it without
    /// spilling captured slice pointers. In place, the input argument is ().
    unsafe fn with_features<I, O, R>(run: impl FnOnce(I, O) -> R, input: I, output: O) -> R;
    unsafe fn prepare_difference(difference: Self) -> Self;

    #[inline(always)]
    unsafe fn sine_mul(sine: Self, difference: Self) -> Self {
        unsafe { Self::mul(sine, difference) }
    }

    #[inline(always)]
    unsafe fn sine_add(acc: Self, sine: Self, difference: Self) -> Self {
        unsafe { Self::fmadd(acc, sine, difference) }
    }

    #[inline(always)]
    unsafe fn sine_sub(acc: Self, sine: Self, difference: Self) -> Self {
        unsafe { Self::nmadd(acc, sine, difference) }
    }
}

// With ordinary loops LLVM still computes residues at runtime at N = 29
// and 31. Give both dimensions constant indices. The largest supported
// length, 31, has 15 pairs. Construction checks this bound.
macro_rules! for_pairs {
    ($first:literal, $half:ident, |$j:ident| $body:block) => {
        for_pairs!(@expand $first, $half, $j, $body,
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15);
    };
    (@expand $first:literal, $half:ident, $j:ident, $body:block, $($index:literal),+) => {
        $(if $first <= $index && $index <= $half {
            const $j: usize = $index;
            $body
        })+
    };
}

/// Each vector lane transforms one column. H is explicit so that the
/// half-turn tables can be fixed-size arrays on stable Rust.
pub struct Prime<V: SimdVector, const N: usize, const H: usize> {
    direction: FftDirection,
    pair: V::Butterfly2,
    cos: [V; H],
    sin: [V; H],
}

impl<V: PrimeVector, const N: usize, const H: usize> Prime<V, N, H> {
    /// # Safety
    /// The planner must have checked the instruction set required by V.
    pub(crate) unsafe fn new(direction: FftDirection) -> Self {
        const {
            assert!(H > 0 && H <= 15 && N == 2 * H + 1);
            // Only primes guarantee a nonzero residue for every pair.
            let mut divisor = 2;
            while divisor * divisor <= N {
                assert!(!N.is_multiple_of(divisor));
                divisor += 1;
            }
            assert!(V::COMPLEX_PER_VECTOR == 1 || V::COMPLEX_PER_VECTOR == 2);
        }
        // Index zero of each table represents one step around the circle.
        // The constant term has weight one and needs no table entry.
        let roots: [_; H] = core::array::from_fn(|j| {
            twiddles::compute_twiddle::<V::ScalarType>(j + 1, N, direction)
        });
        // SAFETY: The caller checked V's features.
        unsafe {
            Self {
                direction,
                pair: V::make_butterfly2(direction),
                cos: roots.map(|w| V::broadcast_scalar(w.re)),
                sin: roots.map(|w| V::broadcast_scalar(w.im)),
            }
        }
    }

    /// Compute bins K and N - K from the same H pairs.
    #[inline(always)]
    fn bins<const K: usize>(&self, x0: V, pairs: &[[V; 2]; H]) -> [V; 2] {
        // SAFETY: Only the feature-checked constructor creates a Prime.
        unsafe {
            // At J = 1 the residue is K itself, always in the first half.
            let mut even = V::fmadd(x0, self.cos[K - 1], pairs[0][0]);
            let mut odd = V::sine_mul(self.sin[K - 1], pairs[0][1]);
            for_pairs!(2, H, |J| {
                // The phase advances K*J steps modulo N. Neither factor is
                // divisible by the prime N, so the residue is nonzero.
                // Reflection into the first half preserves cosine and
                // negates sine. Subtract one for the zero-based tables.
                let r = K * J % N;
                let index = r.min(N - r) - 1;
                let [sum, diff] = pairs[J - 1];
                even = V::fmadd(even, self.cos[index], sum);
                odd = if r > H {
                    V::sine_sub(odd, self.sin[index], diff)
                } else {
                    V::sine_add(odd, self.sin[index], diff)
                };
            });
            self.pair.parallel_fft([even, odd])
        }
    }

    /// Process a single f64 block or the unpaired f32 tail.
    ///
    /// # Safety
    /// The batch helper must supply exactly N readable and writable samples.
    #[inline(always)]
    unsafe fn single(&self, mut buffer: impl SimdComplexArrayMut<V>) {
        // SAFETY: Each load and store covers one sample at an index below N.
        unsafe {
            let input = core::array::from_fn(|i| {
                if V::COMPLEX_PER_VECTOR == 1 {
                    buffer.load(i)
                } else {
                    buffer.load1_lo(i)
                }
            });
            for (i, y) in self.parallel_fft(input).into_iter().enumerate() {
                if V::COMPLEX_PER_VECTOR == 1 {
                    buffer.store(y, i)
                } else {
                    buffer.store1_lo(y, i)
                }
            }
        }
    }

    /// Transpose two adjacent f32 blocks into columns and back.
    ///
    /// # Safety
    /// V holds two complex numbers and the batch helper supplies 2N samples.
    #[inline(always)]
    unsafe fn double(&self, mut buffer: impl SimdComplexArrayMut<V>) {
        // SAFETY: The N full loads and stores partition the 2N samples.
        unsafe {
            // Samples j and N + j occupy opposite lanes because N is odd.
            // Reversing the second vector lines them up for the transpose.
            let packed: [V; N] = core::array::from_fn(|i| buffer.load(2 * i));
            // Vector H spans the boundary. Each vector after it holds
            // columns 2J - 1 and 2J of the second block.
            let mut input = [V::zero_vector(); N];
            input[0] = V::transpose_complex_2x2([packed[0], V::reverse_complex(packed[H])])[0];
            for_pairs!(1, H, |J| {
                let b = V::reverse_complex(packed[H + J]);
                input[2 * J - 1] = V::transpose_complex_2x2([packed[J - 1], b])[1];
                input[2 * J] = V::transpose_complex_2x2([packed[J], b])[0];
            });

            // One vector straddles the two blocks. The first block pairs
            // columns starting at zero, the second starting at one.
            let output = self.parallel_fft(input);
            for j in 0..H {
                let i = 2 * j;
                buffer.store(V::transpose_complex_2x2([output[i], output[i + 1]])[0], i);
                buffer.store(
                    V::transpose_complex_2x2([output[i + 1], output[i + 2]])[1],
                    N + i + 1,
                );
            }
            let boundary = V::transpose_complex_2x2([output[N - 1], V::reverse_complex(output[0])]);
            buffer.store(boundary[0], N - 1);
        }
    }
}

impl<V: PrimeVector, const N: usize, const H: usize> ParallelFft<V, N> for Prime<V, N, H> {
    #[inline(always)]
    fn parallel_fft(&self, data: [V; N]) -> [V; N] {
        // At DC every cosine is one and every sine is zero. Accumulate
        // the pair sums in input order as we prepare the other bins.
        let mut dc = data[0];
        let pairs = core::array::from_fn(|i| {
            let j = i + 1;
            let [sum, diff] = self.pair.parallel_fft([data[j], data[N - j]]);
            // SAFETY: Construction checked the instruction set for V.
            unsafe {
                dc = V::add(dc, sum);
                [sum, V::prepare_difference(diff)]
            }
        });

        let mut out = data;
        out[0] = dc;
        for_pairs!(1, H, |K| {
            [out[K], out[N - K]] = self.bins::<K>(data[0], &pairs);
        });
        out
    }
}

impl<V: SimdVector, const N: usize, const H: usize> Length for Prime<V, N, H> {
    fn len(&self) -> usize {
        N
    }
}

impl<V: SimdVector, const N: usize, const H: usize> Direction for Prime<V, N, H> {
    fn fft_direction(&self) -> FftDirection {
        self.direction
    }
}

impl<T: FftNum, V: PrimeVector, const N: usize, const H: usize> Fft<T> for Prime<V, N, H> {
    fn process_with_scratch(
        &self,
        buffer: &mut [Complex<T>],
        _: &mut [Complex<T>],
    ) -> Result<(), TransformError> {
        assert_eq!(TypeId::of::<T>(), TypeId::of::<V::ScalarType>());
        // SAFETY: T is the vector scalar, construction established CPU
        // support, and the helpers validate the batch before splitting it.
        unsafe {
            let buffer = workaround_transmute_mut(buffer);
            V::with_features(
                |(), buffer| {
                    if V::COMPLEX_PER_VECTOR == 2 {
                        fft_helper_inplace_unroll2x(
                            buffer,
                            N,
                            |b| self.double(b),
                            |b| self.single(b),
                        )
                    } else {
                        fft_helper_inplace(buffer, &mut [], N, 0, |b, _| {
                            self.single(b);
                            Ok(())
                        })
                    }
                },
                (),
                buffer,
            )
        }
    }

    fn process_immutable_with_scratch(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        _: &mut [Complex<T>],
    ) -> Result<(), TransformError> {
        assert_eq!(TypeId::of::<T>(), TypeId::of::<V::ScalarType>());
        // SAFETY: Same invariants as in place. The helpers additionally
        // check that input and output have matching lengths.
        unsafe {
            let input = workaround_transmute(input);
            let output = workaround_transmute_mut(output);
            V::with_features(
                |input, output| {
                    if V::COMPLEX_PER_VECTOR == 2 {
                        fft_helper_immut_unroll2x(
                            input,
                            output,
                            N,
                            |input, output| self.double(DoubleBuf { input, output }),
                            |input, output| self.single(DoubleBuf { input, output }),
                        )
                    } else {
                        fft_helper_immut(input, output, &mut [], N, 0, |input, output, _| {
                            self.single(DoubleBuf { input, output });
                            Ok(())
                        })
                    }
                },
                input,
                output,
            )
        }
    }

    fn process_outofplace_with_scratch(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), TransformError> {
        self.process_immutable_with_scratch(input, output, scratch)
    }

    fn get_inplace_scratch_len(&self) -> usize {
        0
    }
    fn get_outofplace_scratch_len(&self) -> usize {
        0
    }
    fn get_immutable_scratch_len(&self) -> usize {
        0
    }
}

// Keep the planner's length set and the const-generic instantiations in sync.
macro_rules! primes {
    ($($n:literal),+) => {
        pub(crate) const LENGTHS: &[usize] = &[$($n),+];

        /// # Safety
        /// The planner must have verified support for V's instruction set.
        pub(crate) unsafe fn plan<T: FftNum, V: PrimeVector + 'static>(
            n: usize,
            direction: FftDirection,
        ) -> SharedFft<T> {
            match n {
                // SAFETY: The backend check is the caller's responsibility.
                $($n => Arc::new(unsafe { Prime::<V, $n, { $n / 2 }>::new(direction) }),)+
                _ => unreachable!("unregistered prime length"),
            }
        }
    };
}

primes!(7, 11, 13, 17, 19, 23, 29, 31);
