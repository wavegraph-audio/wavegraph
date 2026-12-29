use core::arch::x86_64::*;
use num_complex::Complex;

use crate::FftDirection;
use crate::simd::native::native_ops;
use crate::simd::prime::{Prime, PrimeVector};
use crate::simd::simd_vector::SimdVector;
use crate::sse::sse_butterflies::*;

// Read these indexes from an SseArray and build an array of simd vectors.
// Takes a name of a vector to read from, and a list of indexes to read.
// This statement:
// ```
// let values = read_complex_to_array!(input, {0, 1, 2, 3});
// ```
// is equivalent to:
// ```
// let values = [
//     input.load(0),
//     input.load(1),
//     input.load(2),
//     input.load(3),
// ];
// ```
macro_rules! read_complex_to_array {
    ($input:ident, { $($idx:literal),* }) => {
        [
        $(
            $input.load($idx),
        )*
        ]
    }
}

// Read these indexes from an SseArray and build an array or partially filled simd vectors.
// Takes a name of a vector to read from, and a list of indexes to read.
// This statement:
// ```
// let values = read_partial1_complex_to_array!(input, {0, 1, 2, 3});
// ```
// is equivalent to:
// ```
// let values = [
//     input.load1_lo(0),
//     input.load1_lo(1),
//     input.load1_lo(2),
//     input.load1_lo(3),
// ];
// ```
macro_rules! read_partial1_complex_to_array {
    ($input:ident, { $($idx:literal),* }) => {
        [
        $(
            $input.load1_lo($idx),
        )*
        ]
    }
}

// Write these indexes of an array of simd vectors to the same indexes of an SseArray.
// Takes a name of a vector to read from, one to write to, and a list of indexes.
// This statement:
// ```
// let values = write_complex_to_array!(input, output, {0, 1, 2, 3});
// ```
// is equivalent to:
// ```
// let values = [
//     output.store(input[0], 0),
//     output.store(input[1], 1),
//     output.store(input[2], 2),
//     output.store(input[3], 3),
// ];
// ```
macro_rules! write_complex_to_array {
    ($input:ident, $output:ident, { $($idx:literal),* }) => {
        $(
            $output.store($input[$idx], $idx);
        )*
    }
}

// Write these indexes of an array of simd vectors to the same indexes, multiplied by a stride, of an SseArray.
// Takes a name of a vector to read from, one to write to, an integer stride, and a list of indexes.
// This statement:
// ```
// let values = write_complex_to_array_separate!(input, output, {0, 1, 2, 3});
// ```
// is equivalent to:
// ```
// let values = [
//     output.store(input[0], 0),
//     output.store(input[1], 2),
//     output.store(input[2], 4),
//     output.store(input[3], 6),
// ];
// ```
macro_rules! write_complex_to_array_strided {
    ($input:ident, $output:ident, $stride:literal, { $($idx:literal),* }) => {
        $(
            $output.store($input[$idx], $idx*$stride);
        )*
    }
}

/// Only this module can construct the witness. Generic plans obtain
/// one after checking the CPU. A specialized kernel can also obtain
/// one directly because its caller already established the features.
#[derive(Clone, Copy)]
pub struct Isa(());

impl Isa {
    #[inline]
    fn detect() -> Self {
        assert!(crate::cpu::sse41());
        Self(())
    }
}

#[inline(always)]
#[target_feature(enable = "sse4.1")]
pub(super) fn ops() -> Isa {
    Isa(())
}

impl crate::simd::simd_vector::InstructionSet for Isa {
    #[inline(always)]
    fn with_features<I, O, R>(self, run: impl FnOnce(I, O) -> R, input: I, output: O) -> R {
        #[target_feature(enable = "sse4.1")]
        fn execute<I, O, R>(run: impl FnOnce(I, O) -> R, input: I, output: O) -> R {
            run(input, output)
        }
        // SAFETY: The witness guarantees the features on this CPU.
        unsafe { execute(run, input, output) }
    }
}

impl PrimeVector for __m128 {
    native_ops! {
        sse;
        fn prepare_difference(difference: __m128) -> __m128 { super::sse_utils::Rotate90F32::new(FftDirection::Inverse).rotate(difference) }
    }
}

impl PrimeVector for __m128d {
    native_ops! {
        sse;
        fn prepare_difference(difference: __m128d) -> __m128d { super::sse_utils::Rotate90F64::new(FftDirection::Inverse).rotate(difference) }
    }
}

impl SimdVector for __m128d {
    const COMPLEX_PER_VECTOR: usize = 1;
    const RADIXN_CROSS_LAYER_UNROLL: bool = true;

    type ScalarType = f64;

    type Butterfly2 = SseF64ParallelButterfly2;
    type Butterfly3 = SseF64ParallelButterfly3;
    type Butterfly4 = SseF64ParallelButterfly4;
    type Butterfly5 = SseF64ParallelButterfly5;
    type Butterfly6 = SseF64ParallelButterfly6;
    type Butterfly7 = Prime<Self, 7, 3>;

    type Isa = Isa;
    fn detect() -> Isa {
        Isa::detect()
    }
    crate::simd::simd_vector::complex_lanes!(f64);

    native_ops! {
        sse;
        fn neg(a: __m128d) -> __m128d { _mm_xor_pd(a, _mm_set1_pd(-0.0)) }
        fn add(a: __m128d, b: __m128d) -> __m128d { _mm_add_pd(a, b) }
        fn sub(a: __m128d, b: __m128d) -> __m128d { _mm_sub_pd(a, b) }
        fn mul(a: __m128d, b: __m128d) -> __m128d { _mm_mul_pd(a, b) }
        fn fmadd(acc: __m128d, a: __m128d, b: __m128d) -> __m128d { _mm_add_pd(acc, _mm_mul_pd(a, b)) }
        fn nmadd(acc: __m128d, a: __m128d, b: __m128d) -> __m128d { _mm_sub_pd(acc, _mm_mul_pd(a, b)) }
        fn broadcast_scalar(value: f64) -> __m128d { _mm_set1_pd(value) }
        fn mul_complex(left: __m128d, right: __m128d) -> __m128d {
            // SSE3, taken from Intel performance manual
            let mut temp1 = _mm_unpacklo_pd(right, right);
            let mut temp2 = _mm_unpackhi_pd(right, right);
            temp1 = _mm_mul_pd(temp1, left);
            temp2 = _mm_mul_pd(temp2, left);
            temp2 = _mm_shuffle_pd(temp2, temp2, 0x01);
            _mm_addsub_pd(temp1, temp2)
        }
        fn mul_complex_conjugated(left: __m128d, right: __m128d) -> __m128d {
            // Same partial products as mul_complex, but addsub subtracts the low lane and adds the
            // high one, while conjugating needs the opposite. Negating one input of the addsub and
            // swapping the two gets there, at the cost of one xor against a hoistable constant.
            let mut temp1 = _mm_unpacklo_pd(right, right);
            let mut temp2 = _mm_unpackhi_pd(right, right);
            temp1 = _mm_mul_pd(temp1, left);
            temp2 = _mm_mul_pd(temp2, left);
            temp2 = _mm_shuffle_pd(temp2, temp2, 0x01);
            _mm_addsub_pd(temp2, _mm_xor_pd(temp1, _mm_set1_pd(-0.0)))
        }
    }

    #[inline(always)]
    fn make_butterfly2(direction: FftDirection) -> Self::Butterfly2 {
        Self::Butterfly2::new(direction)
    }
    #[inline(always)]
    fn make_butterfly3(direction: FftDirection) -> Self::Butterfly3 {
        Self::Butterfly3::new(direction)
    }
    #[inline(always)]
    fn make_butterfly4(direction: FftDirection) -> Self::Butterfly4 {
        Self::Butterfly4::new(direction)
    }
    #[inline(always)]
    fn make_butterfly5(direction: FftDirection) -> Self::Butterfly5 {
        Self::Butterfly5::new(direction)
    }
    #[inline(always)]
    fn make_butterfly6(direction: FftDirection) -> Self::Butterfly6 {
        Self::Butterfly6::new(direction)
    }
    #[inline(always)]
    fn make_butterfly7(direction: FftDirection) -> Self::Butterfly7 {
        Self::Butterfly7::new(direction)
    }
}

impl SimdVector for __m128 {
    const COMPLEX_PER_VECTOR: usize = 2;
    const RADIXN_CROSS_LAYER_UNROLL: bool = true;

    type ScalarType = f32;

    type Butterfly2 = SseF32ParallelButterfly2;
    type Butterfly3 = SseF32ParallelButterfly3;
    type Butterfly4 = SseF32ParallelButterfly4;
    type Butterfly5 = SseF32ParallelButterfly5;
    type Butterfly6 = SseF32ParallelButterfly6;
    type Butterfly7 = Prime<Self, 7, 3>;

    type Isa = Isa;
    fn detect() -> Isa {
        Isa::detect()
    }
    crate::simd::simd_vector::complex_lanes!(f32);

    native_ops! {
        sse;
        fn neg(a: __m128) -> __m128 { _mm_xor_ps(a, _mm_set1_ps(-0.0)) }
        fn add(a: __m128, b: __m128) -> __m128 { _mm_add_ps(a, b) }
        fn sub(a: __m128, b: __m128) -> __m128 { _mm_sub_ps(a, b) }
        fn mul(a: __m128, b: __m128) -> __m128 { _mm_mul_ps(a, b) }
        fn fmadd(acc: __m128, a: __m128, b: __m128) -> __m128 { _mm_add_ps(acc, _mm_mul_ps(a, b)) }
        fn nmadd(acc: __m128, a: __m128, b: __m128) -> __m128 { _mm_sub_ps(acc, _mm_mul_ps(a, b)) }
        fn broadcast_scalar(value: f32) -> __m128 { _mm_set1_ps(value) }
        fn mul_complex(left: __m128, right: __m128) -> __m128 {
            //SSE3, taken from Intel performance manual
            let mut temp1 = _mm_shuffle_ps(right, right, 0xA0);
            let mut temp2 = _mm_shuffle_ps(right, right, 0xF5);
            temp1 = _mm_mul_ps(temp1, left);
            temp2 = _mm_mul_ps(temp2, left);
            temp2 = _mm_shuffle_ps(temp2, temp2, 0xB1);
            _mm_addsub_ps(temp1, temp2)
        }
        fn mul_complex_conjugated(left: __m128, right: __m128) -> __m128 {
            // See the f64 version for why this swaps the addsub inputs and negates one of them.
            let mut temp1 = _mm_shuffle_ps(right, right, 0xA0);
            let mut temp2 = _mm_shuffle_ps(right, right, 0xF5);
            temp1 = _mm_mul_ps(temp1, left);
            temp2 = _mm_mul_ps(temp2, left);
            temp2 = _mm_shuffle_ps(temp2, temp2, 0xB1);
            _mm_addsub_ps(temp2, _mm_xor_ps(temp1, _mm_set1_ps(-0.0)))
        }
    }

    #[inline(always)]
    fn make_butterfly2(direction: FftDirection) -> Self::Butterfly2 {
        Self::Butterfly2::new(direction)
    }
    #[inline(always)]
    fn make_butterfly3(direction: FftDirection) -> Self::Butterfly3 {
        Self::Butterfly3::new(direction)
    }
    #[inline(always)]
    fn make_butterfly4(direction: FftDirection) -> Self::Butterfly4 {
        Self::Butterfly4::new(direction)
    }
    #[inline(always)]
    fn make_butterfly5(direction: FftDirection) -> Self::Butterfly5 {
        Self::Butterfly5::new(direction)
    }
    #[inline(always)]
    fn make_butterfly6(direction: FftDirection) -> Self::Butterfly6 {
        Self::Butterfly6::new(direction)
    }
    #[inline(always)]
    fn make_butterfly7(direction: FftDirection) -> Self::Butterfly7 {
        Self::Butterfly7::new(direction)
    }
}

#[cfg(test)]
#[test]
fn complex_lanes() {
    crate::simd::simd_array::check_lanes::<__m128, __m128d>(
        bytemuck::must_cast,
        bytemuck::must_cast,
        bytemuck::must_cast,
    );
}
