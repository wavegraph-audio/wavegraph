use core::arch::wasm32::*;
use core::fmt::Debug;
use num_complex::Complex;

use crate::FftDirection;

use crate::simd::prime::{Prime, PrimeVector};
use crate::simd::simd_vector::{MulSliceAlgorithm, SimdVector};
use crate::wasm_simd::wasm_simd_butterflies::*;

/// Read these indexes from an WasmSimdArray and build an array of simd vectors.
/// Takes a name of a vector to read from, and a list of indexes to read.
/// This statement:
///
/// let values = read_complex_to_array!(input, {0, 1, 2, 3});
///
/// is equivalent to:
///
/// let values = [
///     input.load(0),
///     input.load(1),
///     input.load(2),
///     input.load(3),
/// ];
macro_rules! read_complex_to_array {
    ($input:ident, { $($idx:literal),* }) => {
        [
        $(
            $input.load($idx),
        )*
        ]
    }
}

/// Read these indexes from an WasmSimdArray and build an array or partially filled simd vectors.
/// Takes a name of a vector to read from, and a list of indexes to read.
/// This statement:
///
/// let values = read_partial1_complex_to_array!(input, {0, 1, 2, 3});
///
/// is equivalent to:
///
/// let values = [
///     input.load1_lo(0),
///     input.load1_lo(1),
///     input.load1_lo(2),
///     input.load1_lo(3),
/// ];
///
macro_rules! read_partial1_complex_to_array {
    ($input:ident, { $($idx:literal),* }) => {
        [
        $(
            $input.load1_lo($idx),
        )*
        ]
    }
}

/// Write these indexes of an array of simd vectors to the same indexes of an WasmSimdArray.
/// Takes a name of a vector to read from, one to write to, and a list of indexes.
/// This statement:
///
/// let values = write_complex_to_array!(input, output, {0, 1, 2, 3});
///
/// is equivalent to:
///
/// let values = [
///     output.store(input[0], 0),
///     output.store(input[1], 1),
///     output.store(input[2], 2),
///     output.store(input[3], 3),
/// ];
///
macro_rules! write_complex_to_array {
    ($input:ident, $output:ident, { $($idx:literal),* }) => {
        $(
            $output.store($input[$idx], $idx);
        )*
    }
}

/// Write these indexes of an array of simd vectors to the same indexes, multiplied by a stride, of an WasmSimdArray.
/// Takes a name of a vector to read from, one to write to, an integer stride, and a list of indexes.
/// This statement:
///
/// let values = write_complex_to_array_strided!(input, output, {0, 1, 2, 3});
///
/// is equivalent to:
///
/// let values = [
///     output.store(input[0], 0),
///     output.store(input[1], 2),
///     output.store(input[2], 4),
///     output.store(input[3], 6),
/// ];
///
macro_rules! write_complex_to_array_strided {
    ($input:ident, $output:ident, $stride:literal, { $($idx:literal),* }) => {
        $(
            $output.store($input[$idx], $idx*$stride);
        )*
    }
}

// We need newtypes for wasm vectors, since they don't have different vector types for f32 vs f64
#[derive(Copy, Clone, Debug)]
#[repr(transparent)]
pub struct WasmVector32(pub v128);

#[derive(Copy, Clone, Debug)]
#[repr(transparent)]
pub struct WasmVector64(pub v128);

/// Only this module can construct the witness. The engine validates SIMD
/// support when loading the Wasm module. A specialized kernel can also obtain
/// one directly because its caller already established the features.
#[derive(Clone, Copy)]
pub struct Isa(());

impl Isa {
    #[inline]
    fn detect() -> Self {
        Self(())
    }
}

#[inline(always)]
#[target_feature(enable = "simd128")]
pub(super) fn ops() -> Isa {
    Isa(())
}

impl crate::simd::simd_vector::InstructionSet for Isa {
    #[target_feature(enable = "simd128")]
    fn with_features<I, O, R>(self, run: impl FnOnce(I, O) -> R, input: I, output: O) -> R {
        run(input, output)
    }
}

impl PrimeVector for WasmVector32 {
    #[inline(always)]
    fn prepare_difference(_: Self::Isa, difference: Self) -> Self {
        super::wasm_simd_utils::Rotate90F32::new(FftDirection::Inverse).rotate(difference)
    }
}

impl PrimeVector for WasmVector64 {
    #[inline(always)]
    fn prepare_difference(_: Self::Isa, difference: Self) -> Self {
        super::wasm_simd_utils::Rotate90F64::new(FftDirection::Inverse).rotate(difference)
    }
}

impl SimdVector for WasmVector64 {
    const COMPLEX_PER_VECTOR: usize = 1;
    const RADIXN_CROSS_LAYER_UNROLL: bool = true;

    type ScalarType = f64;

    type Butterfly2 = WasmSimdF64ParallelButterfly2;
    type Butterfly3 = WasmSimdF64ParallelButterfly3;
    type Butterfly4 = WasmSimdF64ParallelButterfly4;
    type Butterfly5 = WasmSimdF64ParallelButterfly5;
    type Butterfly6 = WasmSimdF64ParallelButterfly6;
    type Butterfly7 = Prime<Self, 7, 3>;

    type Isa = Isa;
    fn detect() -> Isa {
        Isa::detect()
    }
    crate::simd::simd_vector::complex_lanes!(f64, Self, |v: Self| v.0);

    #[inline(always)]
    fn neg(_: Self::Isa, a: Self) -> Self {
        Self(f64x2_neg(a.0))
    }
    #[inline(always)]
    fn add(_: Self::Isa, a: Self, b: Self) -> Self {
        Self(f64x2_add(a.0, b.0))
    }
    #[inline(always)]
    fn sub(_: Self::Isa, a: Self, b: Self) -> Self {
        Self(f64x2_sub(a.0, b.0))
    }
    #[inline(always)]
    fn mul(_: Self::Isa, a: Self, b: Self) -> Self {
        Self(f64x2_mul(a.0, b.0))
    }
    #[inline(always)]
    fn fmadd(_: Self::Isa, acc: Self, a: Self, b: Self) -> Self {
        Self(f64x2_add(acc.0, f64x2_mul(a.0, b.0)))
    }
    #[inline(always)]
    fn nmadd(_: Self::Isa, acc: Self, a: Self, b: Self) -> Self {
        Self(f64x2_sub(acc.0, f64x2_mul(a.0, b.0)))
    }

    #[inline(always)]
    fn broadcast_scalar(_: Self::Isa, value: Self::ScalarType) -> Self {
        Self(f64x2_splat(value))
    }

    #[inline(always)]
    fn mul_complex(_: Self::Isa, left: Self, right: Self) -> Self {
        const NEGATE_LEFT: v128 = f64x2(-0.0, 0.0);
        let temp = v128_xor(u64x2_shuffle::<1, 0>(left.0, left.0), NEGATE_LEFT);
        let sum = f64x2_mul(left.0, u64x2_shuffle::<0, 0>(right.0, right.0));
        Self(f64x2_add(
            sum,
            f64x2_mul(temp, u64x2_shuffle::<1, 1>(right.0, right.0)),
        ))
    }

    #[inline(always)]
    fn mul_complex_conjugated(_: Self::Isa, left: Self, right: Self) -> Self {
        // conj(left) * right is (ac + bd) + i(ad - bc), which is mul_complex with the negation
        // moved from the swapped copy of left to the unswapped one. Same instruction count.
        const NEGATE_IMAGINARY: v128 = f64x2(0.0, -0.0);
        let conjugated = v128_xor(left.0, NEGATE_IMAGINARY);
        let swapped = u64x2_shuffle::<1, 0>(left.0, left.0);
        let sum = f64x2_mul(conjugated, u64x2_shuffle::<0, 0>(right.0, right.0));
        Self(f64x2_add(
            sum,
            f64x2_mul(swapped, u64x2_shuffle::<1, 1>(right.0, right.0)),
        ))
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

impl SimdVector for WasmVector32 {
    const COMPLEX_PER_VECTOR: usize = 2;
    const RADIXN_CROSS_LAYER_UNROLL: bool = true;
    // The plain loop autovectorizes to almost the same code as a handwritten deinterleaving loop,
    // and both beat mul_complex on interleaved data.
    const MUL_SLICE_ALGORITHM: MulSliceAlgorithm = MulSliceAlgorithm::Autovectorize;

    type ScalarType = f32;

    type Butterfly2 = WasmSimdF32ParallelButterfly2;
    type Butterfly3 = WasmSimdF32ParallelButterfly3;
    type Butterfly4 = WasmSimdF32ParallelButterfly4;
    type Butterfly5 = WasmSimdF32ParallelButterfly5;
    type Butterfly6 = WasmSimdF32ParallelButterfly6;
    type Butterfly7 = Prime<Self, 7, 3>;

    type Isa = Isa;
    fn detect() -> Isa {
        Isa::detect()
    }
    crate::simd::simd_vector::complex_lanes!(f32, Self, |v: Self| v.0);

    #[inline(always)]
    fn neg(_: Self::Isa, a: Self) -> Self {
        Self(f32x4_neg(a.0))
    }
    #[inline(always)]
    fn add(_: Self::Isa, a: Self, b: Self) -> Self {
        Self(f32x4_add(a.0, b.0))
    }
    #[inline(always)]
    fn sub(_: Self::Isa, a: Self, b: Self) -> Self {
        Self(f32x4_sub(a.0, b.0))
    }
    #[inline(always)]
    fn mul(_: Self::Isa, a: Self, b: Self) -> Self {
        Self(f32x4_mul(a.0, b.0))
    }
    #[inline(always)]
    fn fmadd(_: Self::Isa, acc: Self, a: Self, b: Self) -> Self {
        Self(f32x4_add(acc.0, f32x4_mul(a.0, b.0)))
    }
    #[inline(always)]
    fn nmadd(_: Self::Isa, acc: Self, a: Self, b: Self) -> Self {
        Self(f32x4_sub(acc.0, f32x4_mul(a.0, b.0)))
    }

    #[inline(always)]
    fn broadcast_scalar(_: Self::Isa, value: Self::ScalarType) -> Self {
        Self(f32x4_splat(value))
    }

    #[inline(always)]
    fn mul_complex(_: Self::Isa, left: Self, right: Self) -> Self {
        let temp1 = u32x4_shuffle::<0, 4, 2, 6>(right.0, right.0);
        let temp2 = u32x4_shuffle::<1, 5, 3, 7>(right.0, f32x4_neg(right.0));
        let temp3 = f32x4_mul(temp2, left.0);
        let temp4 = u32x4_shuffle::<1, 0, 3, 2>(temp3, temp3);
        let temp5 = f32x4_mul(temp1, left.0);
        WasmVector32(f32x4_add(temp4, temp5))
    }

    #[inline(always)]
    fn mul_complex_conjugated(_: Self::Isa, left: Self, right: Self) -> Self {
        // conj(left) * right is (ac + bd) + i(ad - bc). Both terms pair a duplicated component of
        // left with right, rather than a duplicated component of right with left as mul_complex
        // does, so the duplication moves to left and right gets the lane swap. Same instruction
        // count either way.
        let dup_re = u32x4_shuffle::<0, 0, 2, 2>(left.0, left.0);
        let dup_im = u32x4_shuffle::<1, 1, 3, 3>(left.0, left.0);
        // right with the components swapped and the new imaginary component negated: (d, -c)
        let swapped = u32x4_shuffle::<1, 4, 3, 6>(right.0, f32x4_neg(right.0));
        let sum = f32x4_mul(dup_re, right.0);
        WasmVector32(f32x4_add(sum, f32x4_mul(dup_im, swapped)))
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
#[wasm_bindgen_test::wasm_bindgen_test]
fn complex_lanes() {
    crate::simd::simd_array::check_lanes::<WasmVector32, WasmVector64>(
        |v| bytemuck::must_cast(v.0),
        |pair| WasmVector64(bytemuck::must_cast(pair)),
        |v| bytemuck::must_cast(v.0),
    );
}
