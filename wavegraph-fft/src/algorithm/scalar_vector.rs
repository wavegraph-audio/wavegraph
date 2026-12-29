use core::ops::Neg;

use num_complex::Complex;

use crate::algorithm::scalar_column_butterflies::{
    ScalarParallelButterfly2, ScalarParallelButterfly3, ScalarParallelButterfly4,
    ScalarParallelButterfly5, ScalarParallelButterfly6, ScalarParallelButterfly7,
};
use crate::simd::simd_vector::{MulSliceAlgorithm, SimdVector};
use crate::{FftDirection, FftNum};

// Adapter for SimdVector. If we pretend that a Complex<T> is a simd vector, we can plug Complex<T> into the simd-based algorithms and avoid having separate scalar and simd implementations
// We obviously won't be directly using simd intrinsics, but the fact that the simd algorithms are optimized for simd should make the scalar code highly auto-simd-able anyways.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "A scalar lane implements vector arithmetic with floating-point complex numbers."
)]
impl<T: FftNum> SimdVector for Complex<T> {
    const COMPLEX_PER_VECTOR: usize = 1;

    // The unroll severely hurts wasm32 scalar performance, but significantly benefits other platforms, so disable it just for wasm
    const RADIXN_CROSS_LAYER_UNROLL: bool = !cfg!(target_arch = "wasm32");

    // A vector here is a single complex number, so both choices are a loop over complex numbers,
    // and only the plain one leaves LLVM free to vectorize it the way it sees fit.
    const MUL_SLICE_ALGORITHM: MulSliceAlgorithm = MulSliceAlgorithm::Autovectorize;

    type ScalarType = T;

    type Butterfly2 = ScalarParallelButterfly2<T>;
    type Butterfly3 = ScalarParallelButterfly3<T>;
    type Butterfly4 = ScalarParallelButterfly4<T>;
    type Butterfly5 = ScalarParallelButterfly5<T>;
    type Butterfly6 = ScalarParallelButterfly6<T>;
    type Butterfly7 = ScalarParallelButterfly7<T>;

    type Isa = ();
    fn detect() {}
    #[inline(always)]
    fn from_pair(lo: Self, _: Self) -> Self {
        lo
    }
    #[inline(always)]
    fn to_pair(self) -> [Self; 2] {
        [self; 2]
    }

    fn neg(_: (), a: Self) -> Self {
        a.neg()
    }

    fn add(_: (), a: Self, b: Self) -> Self {
        a + b
    }

    fn sub(_: (), a: Self, b: Self) -> Self {
        a - b
    }

    fn mul(_: (), a: Self, b: Self) -> Self {
        Complex {
            re: a.re * b.re,
            im: a.im * b.im,
        }
    }

    fn fmadd(_: (), acc: Self, a: Self, b: Self) -> Self {
        Complex {
            re: a.re * b.re + acc.re,
            im: a.im * b.im + acc.im,
        }
    }

    fn nmadd(_: (), acc: Self, a: Self, b: Self) -> Self {
        Complex {
            re: -a.re * b.re + acc.re,
            im: -a.im * b.im + acc.im,
        }
    }

    fn broadcast_scalar(_: (), value: Self::ScalarType) -> Self {
        Complex {
            re: value,
            im: value,
        }
    }

    fn mul_complex(_: (), left: Self, right: Self) -> Self {
        left * right
    }

    fn mul_complex_conjugated(_: (), left: Self, right: Self) -> Self {
        left.conj() * right
    }

    fn make_butterfly2(direction: FftDirection) -> Self::Butterfly2 {
        Self::Butterfly2::new(direction)
    }
    fn make_butterfly3(direction: FftDirection) -> Self::Butterfly3 {
        Self::Butterfly3::new(direction)
    }
    fn make_butterfly4(direction: FftDirection) -> Self::Butterfly4 {
        Self::Butterfly4::new(direction)
    }
    fn make_butterfly5(direction: FftDirection) -> Self::Butterfly5 {
        Self::Butterfly5::new(direction)
    }
    fn make_butterfly6(direction: FftDirection) -> Self::Butterfly6 {
        Self::Butterfly6::new(direction)
    }
    fn make_butterfly7(direction: FftDirection) -> Self::Butterfly7 {
        Self::Butterfly7::new(direction)
    }
}
