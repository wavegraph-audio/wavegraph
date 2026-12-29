use core::arch::aarch64::*;
use num_complex::Complex;

use crate::FftDirection;
use crate::simd::native::native_ops;
use crate::simd::simd_vector::SimdVector;

use super::neon_butterflies::*;
use crate::simd::prime::{Prime, PrimeVector};

// Read these indexes from an NeonArray and build an array of simd vectors.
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

// Read these indexes from an NeonArray and build an array or partially filled simd vectors.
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

// Write these indexes of an array of simd vectors to the same indexes of an NeonArray.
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

// Write these indexes of an array of simd vectors to the same indexes, multiplied by a stride, of an NeonArray.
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
        assert!(crate::cpu::neon());
        Self(())
    }
}

#[inline(always)]
#[target_feature(enable = "neon")]
pub(super) fn ops() -> Isa {
    Isa(())
}

impl crate::simd::simd_vector::InstructionSet for Isa {
    #[inline(always)]
    fn with_features<I, O, R>(self, run: impl FnOnce(I, O) -> R, input: I, output: O) -> R {
        #[target_feature(enable = "neon")]
        fn execute<I, O, R>(run: impl FnOnce(I, O) -> R, input: I, output: O) -> R {
            run(input, output)
        }
        // SAFETY: The witness guarantees the features on this CPU.
        unsafe { execute(run, input, output) }
    }
}

impl PrimeVector for float32x4_t {
    native_ops! {
        neon;
        fn prepare_difference(difference: float32x4_t) -> float32x4_t { super::neon_utils::Rotate90F32::new(FftDirection::Inverse).rotate(difference) }
    }
}

impl PrimeVector for float64x2_t {
    native_ops! {
        neon;
        fn prepare_difference(difference: float64x2_t) -> float64x2_t { super::neon_utils::Rotate90F64::new(FftDirection::Inverse).rotate(difference) }
    }
}

impl SimdVector for float64x2_t {
    const COMPLEX_PER_VECTOR: usize = 1;
    const RADIXN_CROSS_LAYER_UNROLL: bool = true;

    type ScalarType = f64;

    type Butterfly2 = NeonF64ParallelButterfly2;
    type Butterfly3 = NeonF64ParallelButterfly3;
    type Butterfly4 = NeonF64ParallelButterfly4;
    type Butterfly5 = NeonF64ParallelButterfly5;
    type Butterfly6 = NeonF64ParallelButterfly6;
    type Butterfly7 = Prime<Self, 7, 3>;

    type Isa = Isa;
    fn detect() -> Isa {
        Isa::detect()
    }
    crate::simd::simd_vector::complex_lanes!(f64);

    native_ops! {
        neon;
        fn neg(a: float64x2_t) -> float64x2_t { vnegq_f64(a) }
        fn add(a: float64x2_t, b: float64x2_t) -> float64x2_t { vaddq_f64(a, b) }
        fn sub(a: float64x2_t, b: float64x2_t) -> float64x2_t { vsubq_f64(a, b) }
        fn mul(a: float64x2_t, b: float64x2_t) -> float64x2_t { vmulq_f64(a, b) }
        fn fmadd(acc: float64x2_t, a: float64x2_t, b: float64x2_t) -> float64x2_t { vfmaq_f64(acc, a, b) }
        fn nmadd(acc: float64x2_t, a: float64x2_t, b: float64x2_t) -> float64x2_t { vfmaq_f64(acc, a, vnegq_f64(b)) }
        fn broadcast_scalar(value: f64) -> float64x2_t { vmovq_n_f64(value) }
        fn mul_complex(left: float64x2_t, right: float64x2_t) -> float64x2_t {
            let neg = bytemuck::must_cast([1_u64 << 63, 0]);
            let swapped = vextq_f64(left, left, 1);
            let temp = vreinterpretq_f64_u64(veorq_u64(neg, vreinterpretq_u64_f64(swapped)));
            let sum = vmulq_laneq_f64::<0>(left, right);
            vfmaq_laneq_f64::<1>(sum, temp, right)
        }
        fn mul_complex_conjugated(left: float64x2_t, right: float64x2_t) -> float64x2_t {
            // conj(left) * right is (ac + bd) + i(ad - bc), so the real part of right multiplies
            // the conjugated left and the imaginary part multiplies a plain lane swap of it. That
            // is the same shape as mul_complex, with the negation moved from the swapped vector to
            // the unswapped one.
            let neg = bytemuck::must_cast([0, 1_u64 << 63]);
            let conjugated = vreinterpretq_f64_u64(veorq_u64(neg, vreinterpretq_u64_f64(left)));
            let swapped = vextq_f64(left, left, 1);
            let sum = vmulq_laneq_f64::<0>(conjugated, right);
            vfmaq_laneq_f64::<1>(sum, swapped, right)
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

impl SimdVector for float32x4_t {
    const COMPLEX_PER_VECTOR: usize = 2;
    const RADIXN_CROSS_LAYER_UNROLL: bool = true;
    type ScalarType = f32;

    type Butterfly2 = NeonF32ParallelButterfly2;
    type Butterfly3 = NeonF32ParallelButterfly3;
    type Butterfly4 = NeonF32ParallelButterfly4;
    type Butterfly5 = NeonF32ParallelButterfly5;
    type Butterfly6 = NeonF32ParallelButterfly6;
    type Butterfly7 = Prime<Self, 7, 3>;

    type Isa = Isa;
    fn detect() -> Isa {
        Isa::detect()
    }
    crate::simd::simd_vector::complex_lanes!(f32);

    native_ops! {
        neon;
        fn neg(a: float32x4_t) -> float32x4_t { vnegq_f32(a) }
        fn add(a: float32x4_t, b: float32x4_t) -> float32x4_t { vaddq_f32(a, b) }
        fn sub(a: float32x4_t, b: float32x4_t) -> float32x4_t { vsubq_f32(a, b) }
        fn mul(a: float32x4_t, b: float32x4_t) -> float32x4_t { vmulq_f32(a, b) }
        fn fmadd(acc: float32x4_t, a: float32x4_t, b: float32x4_t) -> float32x4_t { vfmaq_f32(acc, a, b) }
        fn nmadd(acc: float32x4_t, a: float32x4_t, b: float32x4_t) -> float32x4_t { vfmaq_f32(acc, a, vnegq_f32(b)) }
        fn broadcast_scalar(value: f32) -> float32x4_t { vmovq_n_f32(value) }
        fn mul_complex(left: float32x4_t, right: float32x4_t) -> float32x4_t {
            // ARMv8.2-A introduced vcmulq_f32 and vcmlaq_f32 for complex multiplication, these intrinsics are not yet available.
            let temp1 = vtrn1q_f32(right, right);
            let temp2 = vtrn2q_f32(right, vnegq_f32(right));
            let temp3 = vmulq_f32(temp2, left);
            let temp4 = vrev64q_f32(temp3);
            vfmaq_f32(temp4, temp1, left)
        }
        fn mul_complex_conjugated(left: float32x4_t, right: float32x4_t) -> float32x4_t {
            // conj(left) * right is (ac + bd) + i(ad - bc). Both terms pair a duplicated component
            // of left with right, rather than a duplicated component of right with left as
            // mul_complex does, so the duplication moves to left and right gets the lane swap.
            // Same instruction count either way.
            let dup_re = vtrn1q_f32(left, left);
            let dup_im = vtrn2q_f32(left, left);
            // right with the components swapped and the new imaginary component negated: (d, -c)
            let swapped = vreinterpretq_f32_u32(veorq_u32(
                vreinterpretq_u32_f32(vrev64q_f32(right)),
                bytemuck::must_cast([0.0_f32, -0.0, 0.0, -0.0]),
            ));
            let sum = vmulq_f32(dup_re, right);
            vfmaq_f32(sum, dup_im, swapped)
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
    crate::simd::simd_array::check_lanes::<float32x4_t, float64x2_t>(
        bytemuck::must_cast,
        bytemuck::must_cast,
        bytemuck::must_cast,
    );
}
