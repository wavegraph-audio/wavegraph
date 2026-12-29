use core::arch::aarch64::*;
use num_complex::Complex;

use crate::FftDirection;
use crate::simd::native::native_ops;
use crate::simd::simd_vector::SimdVector;

use super::fcma_butterflies::*;
use crate::simd::prime::{Prime, PrimeVector};

// Read these indexes from an FcmaArray and build an array of simd vectors.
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

// Read these indexes from an FcmaArray and build an array or partially filled simd vectors.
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

// Write these indexes of an array of simd vectors to the same indexes of an FcmaArray.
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

// Write these indexes of an array of simd vectors to the same indexes, multiplied by a stride, of an FcmaArray.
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

// The `SimdVector` impls, which let this backend use the algorithms in `src/simd`. The trait is
// named by path instead of imported, because importing it would make methods like
// `Self::parallel_butterfly2` ambiguous with the backend's own vector trait.

/// `float64x2_t`, wrapped so that it can carry an FCMA `SimdVector` impl.
///
/// The FCMA backend's vector types are the plain NEON ones, and the NEON backend already
/// implements `SimdVector` for those, so FCMA needs types of its own to hang its impls on. The
/// wrapper only exists at the `SimdVector` boundary: every method unwraps immediately and calls
/// the same FCMA code the rest of the backend uses.
#[derive(Copy, Clone, Debug)]
#[repr(transparent)]
pub struct FcmaVector64(pub float64x2_t);

/// Only this module can construct the witness. Generic plans obtain
/// one after checking the CPU. A specialized kernel can also obtain
/// one directly because its caller already established the features.
#[derive(Clone, Copy)]
pub struct Isa(());

impl Isa {
    #[inline]
    fn detect() -> Self {
        assert!(crate::cpu::fcma());
        Self(())
    }
}

#[inline(always)]
#[target_feature(enable = "neon,fcma")]
pub(super) fn ops() -> Isa {
    Isa(())
}

impl crate::simd::simd_vector::InstructionSet for Isa {
    #[inline(always)]
    fn with_features<I, O, R>(self, run: impl FnOnce(I, O) -> R, input: I, output: O) -> R {
        #[target_feature(enable = "neon,fcma")]
        fn execute<I, O, R>(run: impl FnOnce(I, O) -> R, input: I, output: O) -> R {
            run(input, output)
        }
        // SAFETY: The witness guarantees the features on this CPU.
        unsafe { execute(run, input, output) }
    }
}

impl<V: FcmaVector> PrimeVector for V {
    // FCMA rotates the difference in the multiply itself.
    #[inline(always)]
    fn prepare_difference(_: Self::Isa, difference: Self) -> Self {
        difference
    }

    #[inline(always)]
    fn sine_mul(isa: Self::Isa, sine: Self, difference: Self) -> Self {
        Self::mul_rotate90(isa, sine, difference)
    }

    #[inline(always)]
    fn sine_add(isa: Self::Isa, acc: Self, sine: Self, difference: Self) -> Self {
        Self::fmadd_rotate90(isa, acc, sine, difference)
    }

    #[inline(always)]
    fn sine_sub(isa: Self::Isa, acc: Self, sine: Self, difference: Self) -> Self {
        Self::nmadd_rotate90(isa, acc, sine, difference)
    }
}

impl SimdVector for FcmaVector64 {
    const COMPLEX_PER_VECTOR: usize = 1;
    const RADIXN_CROSS_LAYER_UNROLL: bool = true;

    type ScalarType = f64;

    type Butterfly2 = FcmaF64ParallelButterfly2;
    type Butterfly3 = FcmaF64ParallelButterfly3;
    type Butterfly4 = FcmaF64ParallelButterfly4;
    type Butterfly5 = FcmaF64ParallelButterfly5;
    type Butterfly6 = FcmaF64ParallelButterfly6;
    type Butterfly7 = Prime<Self, 7, 3>;

    type Isa = Isa;
    fn detect() -> Isa {
        Isa::detect()
    }
    crate::simd::simd_vector::complex_lanes!(f64, Self, |v: Self| v.0);

    native_ops! {
        fcma;
        fn neg(a: FcmaVector64) -> FcmaVector64 { FcmaVector64(vnegq_f64(a.0)) }
        fn add(a: FcmaVector64, b: FcmaVector64) -> FcmaVector64 { FcmaVector64(vaddq_f64(a.0, b.0)) }
        fn sub(a: FcmaVector64, b: FcmaVector64) -> FcmaVector64 { FcmaVector64(vsubq_f64(a.0, b.0)) }
        fn mul(a: FcmaVector64, b: FcmaVector64) -> FcmaVector64 { FcmaVector64(vmulq_f64(a.0, b.0)) }
        fn fmadd(acc: FcmaVector64, a: FcmaVector64, b: FcmaVector64) -> FcmaVector64 { FcmaVector64(vfmaq_f64(acc.0, a.0, b.0)) }
        fn nmadd(acc: FcmaVector64, a: FcmaVector64, b: FcmaVector64) -> FcmaVector64 {
            FcmaVector64(vfmsq_f64(acc.0, a.0, b.0))
        }
        fn broadcast_scalar(value: f64) -> FcmaVector64 { FcmaVector64(vmovq_n_f64(value)) }
        fn mul_complex(left: FcmaVector64, right: FcmaVector64) -> FcmaVector64 {
            // The complex multiplication instructions are all multiply-accumulate,
            // so start from a zero accumulator.
            let zero = vmovq_n_f64(0.0);
            let temp = vcmlaq_f64(zero, left.0, right.0);
            FcmaVector64(vcmlaq_rot90_f64(temp, left.0, right.0))
        }
        fn mul_complex_conjugated(left: FcmaVector64, right: FcmaVector64) -> FcmaVector64 {
            // The rot90 step of mul_complex adds (-bd, bc), and conjugating the left input flips
            // the sign of both, which is exactly what rot270 adds. So this costs the same as
            // mul_complex.
            let zero = vmovq_n_f64(0.0);
            let temp = vcmlaq_f64(zero, left.0, right.0);
            FcmaVector64(vcmlaq_rot270_f64(temp, left.0, right.0))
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

/// `float32x4_t`, wrapped so that it can carry an FCMA `SimdVector` impl. See
/// [`FcmaVector64`].
#[derive(Copy, Clone, Debug)]
#[repr(transparent)]
pub struct FcmaVector32(pub float32x4_t);

impl SimdVector for FcmaVector32 {
    const COMPLEX_PER_VECTOR: usize = 2;
    const RADIXN_CROSS_LAYER_UNROLL: bool = true;

    type ScalarType = f32;

    type Butterfly2 = FcmaF32ParallelButterfly2;
    type Butterfly3 = FcmaF32ParallelButterfly3;
    type Butterfly4 = FcmaF32ParallelButterfly4;
    type Butterfly5 = FcmaF32ParallelButterfly5;
    type Butterfly6 = FcmaF32ParallelButterfly6;
    type Butterfly7 = Prime<Self, 7, 3>;

    type Isa = Isa;
    fn detect() -> Isa {
        Isa::detect()
    }
    crate::simd::simd_vector::complex_lanes!(f32, Self, |v: Self| v.0);

    native_ops! {
        fcma;
        fn neg(a: FcmaVector32) -> FcmaVector32 { FcmaVector32(vnegq_f32(a.0)) }
        fn add(a: FcmaVector32, b: FcmaVector32) -> FcmaVector32 { FcmaVector32(vaddq_f32(a.0, b.0)) }
        fn sub(a: FcmaVector32, b: FcmaVector32) -> FcmaVector32 { FcmaVector32(vsubq_f32(a.0, b.0)) }
        fn mul(a: FcmaVector32, b: FcmaVector32) -> FcmaVector32 { FcmaVector32(vmulq_f32(a.0, b.0)) }
        fn fmadd(acc: FcmaVector32, a: FcmaVector32, b: FcmaVector32) -> FcmaVector32 { FcmaVector32(vfmaq_f32(acc.0, a.0, b.0)) }
        fn nmadd(acc: FcmaVector32, a: FcmaVector32, b: FcmaVector32) -> FcmaVector32 {
            FcmaVector32(vfmsq_f32(acc.0, a.0, b.0))
        }
        fn broadcast_scalar(value: f32) -> FcmaVector32 { FcmaVector32(vmovq_n_f32(value)) }
        fn mul_complex(left: FcmaVector32, right: FcmaVector32) -> FcmaVector32 {
            // The complex multiplication instructions are all multiply-accumulate,
            // so start from a zero accumulator.
            let zero = vmovq_n_f32(0.0);
            let temp = vcmlaq_f32(zero, left.0, right.0);
            FcmaVector32(vcmlaq_rot90_f32(temp, left.0, right.0))
        }
        fn mul_complex_conjugated(left: FcmaVector32, right: FcmaVector32) -> FcmaVector32 {
            // See the f64 version: rot270 adds the rot90 term with both signs flipped, which is
            // the same as conjugating the left input, so this costs the same as mul_complex.
            let zero = vmovq_n_f32(0.0);
            let temp = vcmlaq_f32(zero, left.0, right.0);
            FcmaVector32(vcmlaq_rot270_f32(temp, left.0, right.0))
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

// A trait for FCMA-only operations
pub trait FcmaVector: SimdVector<Isa = Isa> {
    /// Rotates `b` by 90 degrees and multiplies it by the real number `a`, which must be
    /// broadcast to both halves of every complex element. One FCMA instruction does the whole
    /// thing, so the rotation is free.
    fn mul_rotate90(_: Self::Isa, a: Self, b: Self) -> Self;

    /// Rotates `b` by 90 degrees, multiplies it by the real number `a`, and adds the result to
    /// `acc`. See `mul_rotate90` for the requirement on `a`.
    fn fmadd_rotate90(_: Self::Isa, acc: Self, a: Self, b: Self) -> Self;

    /// Rotates `b` by 90 degrees, multiplies it by the real number `a`, and subtracts the result
    /// from `acc`. See `mul_rotate90` for the requirement on `a`.
    fn nmadd_rotate90(_: Self::Isa, acc: Self, a: Self, b: Self) -> Self;
}

impl FcmaVector for FcmaVector64 {
    native_ops! {
        fcma;
        fn mul_rotate90(a: FcmaVector64, b: FcmaVector64) -> FcmaVector64 {
            let zero = vmovq_n_f64(0.0);
            FcmaVector64(vcmlaq_rot90_f64(zero, a.0, b.0))
        }
        fn fmadd_rotate90(acc: FcmaVector64, a: FcmaVector64, b: FcmaVector64) -> FcmaVector64 { FcmaVector64(vcmlaq_rot90_f64(acc.0, a.0, b.0)) }
        fn nmadd_rotate90(acc: FcmaVector64, a: FcmaVector64, b: FcmaVector64) -> FcmaVector64 { FcmaVector64(vcmlaq_rot270_f64(acc.0, a.0, b.0)) }
    }
}

impl FcmaVector for FcmaVector32 {
    native_ops! {
        fcma;
        fn mul_rotate90(a: FcmaVector32, b: FcmaVector32) -> FcmaVector32 {
            let zero = vmovq_n_f32(0.0);
            FcmaVector32(vcmlaq_rot90_f32(zero, a.0, b.0))
        }
        fn fmadd_rotate90(acc: FcmaVector32, a: FcmaVector32, b: FcmaVector32) -> FcmaVector32 { FcmaVector32(vcmlaq_rot90_f32(acc.0, a.0, b.0)) }
        fn nmadd_rotate90(acc: FcmaVector32, a: FcmaVector32, b: FcmaVector32) -> FcmaVector32 { FcmaVector32(vcmlaq_rot270_f32(acc.0, a.0, b.0)) }
    }
}

#[cfg(test)]
#[test]
fn complex_lanes() {
    crate::simd::simd_array::check_lanes::<FcmaVector32, FcmaVector64>(
        |v| bytemuck::must_cast(v.0),
        |pair| FcmaVector64(bytemuck::must_cast(pair)),
        |v| bytemuck::must_cast(v.0),
    );
}
