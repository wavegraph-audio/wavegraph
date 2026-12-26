//! Data layout for scalar butterflies and mixed-radix transposes.

use crate::FftNum;
#[cfg(feature = "alloc")]
use crate::common::RadixFactor;
use core::ops::{Deref, DerefMut};
use num_complex::Complex;

/// Treat each consecutive pair of real values as one FFT slot. Used for
/// DCT scratch and to write inverse real FFT samples directly to the output.
pub(crate) fn into_complex_mut<T>(values: &mut [T]) -> &mut [Complex<T>] {
    let (pairs, remainder) = values.as_chunks_mut::<2>();
    assert!(remainder.is_empty(), "FFT storage must contain whole pairs");
    // SAFETY: Complex<T> is repr(C) with exactly two fields of type T
    // in real, imaginary order. It has the size, alignment, and valid
    // representations of [T; 2]. The unique borrow covers the same
    // bytes and cannot outlive the input slice.
    unsafe { core::slice::from_raw_parts_mut(pairs.as_mut_ptr().cast(), pairs.len()) }
}

#[cfg(feature = "alloc")]
/// Transpose a row-major rectangle. A sample in row `y`, column `x`
/// moves from `y * width + x` to `x * height + y`. Visiting one column
/// at a time makes consecutive writes contiguous.
///
/// # Safety
/// The product `width * height` must fit in `usize` and both buffers.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the caller supplies a complete rectangle and both coordinates are in range"
)]
pub unsafe fn transpose_small<T: Copy>(width: usize, height: usize, input: &[T], output: &mut [T]) {
    unsafe {
        for x in 0..width {
            for y in 0..height {
                let input_index = x + y * width;
                let output_index = y + x * height;

                *output.get_unchecked_mut(output_index) = *input.get_unchecked(input_index);
            }
        }
    }
}

#[cfg(feature = "alloc")]
/// Multiply each sample by its twiddle while transposing. Reading both
/// tables in input order avoids a separate pass over the rectangle.
///
/// # Safety
/// Each buffer must cover the full `width * height` rectangle.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "indices are bounded by the checked rectangle and twiddles multiply complex samples"
)]
pub unsafe fn transpose_small_twiddle<T: FftNum>(
    width: usize,
    height: usize,
    input: &[Complex<T>],
    output: &mut [Complex<T>],
    twiddles: &[Complex<T>],
) {
    unsafe {
        let area = width
            .checked_mul(height)
            .expect("transpose dimensions fit usize");
        assert!(input.len() >= area);
        assert!(output.len() >= area);
        assert!(twiddles.len() >= area);

        #[cfg(all(target_arch = "aarch64", feature = "neon"))]
        {
            // Scalar plans reach this path without going through the NEON planner.
            if crate::cpu::neon()
                && crate::neon::neon_utils::transpose_small_twiddle(
                    width, height, input, output, twiddles,
                )
            {
                return;
            }
        }

        for y in 0..height {
            for x in 0..width {
                let in_idx = x + y * width;
                let out_idx = y + x * height;
                let val = *input.get_unchecked(in_idx);
                let tw = *twiddles.get_unchecked(in_idx);
                *output.get_unchecked_mut(out_idx) = val * tw;
            }
        }
    }
}

#[cfg(feature = "alloc")]
/// Recover the concrete scalar type chosen by a SIMD planner.
///
/// # Safety
/// The caller must establish that `T` and `U` are the same type. The
/// generic kernel cannot express this equality in its type parameters.
pub unsafe fn workaround_transmute<T, U>(slice: &[T]) -> &[U] {
    unsafe { core::slice::from_raw_parts(slice.as_ptr().cast(), slice.len()) }
}

#[cfg(feature = "alloc")]
/// Recover the concrete scalar type for a writable SIMD buffer.
///
/// # Safety
/// As in [`workaround_transmute`], `T` and `U` must be the same type.
pub unsafe fn workaround_transmute_mut<T, U>(slice: &mut [T]) -> &mut [U] {
    unsafe { core::slice::from_raw_parts_mut(slice.as_mut_ptr().cast(), slice.len()) }
}

/// Butterflies address their input and output by the same index, whether
/// the transform runs in place or writes to a separate buffer.
pub(crate) trait LoadStore<T: FftNum>: DerefMut {
    /// # Safety
    /// `idx` must be within the input block.
    unsafe fn load(&self, idx: usize) -> Complex<T>;

    /// # Safety
    /// `idx` must be within the output block.
    unsafe fn store(&mut self, val: Complex<T>, idx: usize);
}

impl<T: FftNum> LoadStore<T> for &mut [Complex<T>] {
    #[inline(always)]
    unsafe fn load(&self, idx: usize) -> Complex<T> {
        unsafe {
            debug_assert!(idx < self.len());
            *self.get_unchecked(idx)
        }
    }
    #[inline(always)]
    unsafe fn store(&mut self, val: Complex<T>, idx: usize) {
        unsafe {
            debug_assert!(idx < self.len());
            *self.get_unchecked_mut(idx) = val;
        }
    }
}
impl<T: FftNum, const N: usize> LoadStore<T> for &mut [Complex<T>; N] {
    #[inline(always)]
    unsafe fn load(&self, idx: usize) -> Complex<T> {
        unsafe {
            debug_assert!(idx < self.len());
            *self.get_unchecked(idx)
        }
    }
    #[inline(always)]
    unsafe fn store(&mut self, val: Complex<T>, idx: usize) {
        unsafe {
            debug_assert!(idx < self.len());
            *self.get_unchecked_mut(idx) = val;
        }
    }
}

pub(crate) struct DoubleBuf<'a, T> {
    pub input: &'a [Complex<T>],
    pub output: &'a mut [Complex<T>],
}
impl<'a, T> Deref for DoubleBuf<'a, T> {
    type Target = [Complex<T>];
    fn deref(&self) -> &Self::Target {
        self.input
    }
}
impl<'a, T> DerefMut for DoubleBuf<'a, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.output
    }
}
impl<'a, T: FftNum> LoadStore<T> for DoubleBuf<'a, T> {
    #[inline(always)]
    unsafe fn load(&self, idx: usize) -> Complex<T> {
        unsafe {
            debug_assert!(idx < self.input.len());
            *self.input.get_unchecked(idx)
        }
    }
    #[inline(always)]
    unsafe fn store(&mut self, val: Complex<T>, idx: usize) {
        unsafe {
            debug_assert!(idx < self.output.len());
            *self.output.get_unchecked_mut(idx) = val;
        }
    }
}

#[cfg(feature = "alloc")]
/// Reverse the low `rev_digits` digits of `value` in radix `D`. Each
/// remainder gives the next least significant digit. Appending it to the
/// result reverses the order. For radix 4 each digit spans two bits and
/// the order of the bits inside a digit stays fixed.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the radix exceeds one and the reversed digits span the same representable transform"
)]
pub fn reverse_bits<const D: usize>(value: usize, rev_digits: u32) -> usize {
    assert!(D > 1);

    let mut result: usize = 0;
    let mut value = value;
    for _ in 0..rev_digits {
        result = (result * D) + (value % D);
        value /= D;
    }
    result
}

#[cfg(feature = "alloc")]
// computes `n` such that `D ^ n == value`. Returns `None` if `value` is not a perfect power of `D`, otherwise returns `Some(n)`
#[allow(
    clippy::arithmetic_side_effects,
    reason = "D is at least two and every iteration removes at least one bit"
)]
pub fn compute_logarithm<const D: usize>(value: usize) -> Option<u32> {
    if value == 0 || D < 2 {
        return None;
    }

    let mut current_exponent = 0;
    let mut current_value = value;

    while current_value.is_multiple_of(D) {
        current_exponent += 1;
        current_value /= D;
    }

    if current_value == 1 {
        Some(current_exponent)
    } else {
        None
    }
}

#[cfg(feature = "alloc")]
pub(crate) struct TransposeFactor {
    pub factor: RadixFactor,
    pub count: u8,
}

#[cfg(feature = "alloc")]
// Divide `value` by the provided array of factors, and push the remainders into a new number
// When all of the provided factors are 2, this is exactly equal to a bit reversal
// When some of the factors are not 2, think of this as a "generalization" of a bit reversal, to something like a "Remainder reversal".
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the product of the supplied radices is the validated transpose width"
)]
pub(crate) fn reverse_remainders(value: usize, factors: &[TransposeFactor]) -> usize {
    let mut result: usize = 0;
    let mut value = value;
    for f in factors.iter() {
        match f.factor {
            RadixFactor::Factor2 => {
                for _ in 0..f.count {
                    result = (result * 2) + (value % 2);
                    value /= 2;
                }
            }
            RadixFactor::Factor3 => {
                for _ in 0..f.count {
                    result = (result * 3) + (value % 3);
                    value /= 3;
                }
            }
            RadixFactor::Factor4 => {
                for _ in 0..f.count {
                    result = (result * 4) + (value % 4);
                    value /= 4;
                }
            }
            RadixFactor::Factor5 => {
                for _ in 0..f.count {
                    result = (result * 5) + (value % 5);
                    value /= 5;
                }
            }
            RadixFactor::Factor6 => {
                for _ in 0..f.count {
                    result = (result * 6) + (value % 6);
                    value /= 6;
                }
            }
            RadixFactor::Factor7 => {
                for _ in 0..f.count {
                    result = (result * 7) + (value % 7);
                    value /= 7;
                }
            }
        }
    }
    result
}

#[cfg(all(test, feature = "alloc"))]
mod unit_tests {
    use super::*;
    use crate::test_utils::random_signal;
    use alloc::vec::Vec;
    use num_complex::Complex;
    use num_traits::Zero;

    #[test]
    fn test_transpose_small() {
        let sizes: Vec<usize> = (1..16).collect();

        for &width in &sizes {
            for &height in &sizes {
                let len = width * height;

                let input: Vec<Complex<f32>> = random_signal(len);
                let mut output = vec![Zero::zero(); len];

                unsafe { transpose_small(width, height, &input, &mut output) };

                for x in 0..width {
                    for y in 0..height {
                        assert_eq!(
                            input[x + y * width],
                            output[y + x * height],
                            "x = {}, y = {}",
                            x,
                            y
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_transpose_small_twiddle() {
        let sizes: Vec<usize> = (1..16).collect();

        for &width in &sizes {
            for &height in &sizes {
                let len = width * height;

                // Test f32
                let input_f32: Vec<Complex<f32>> = random_signal(len);
                let twiddles_f32: Vec<Complex<f32>> = random_signal(len);
                let mut output_f32 = vec![Zero::zero(); len];
                unsafe {
                    transpose_small_twiddle(
                        width,
                        height,
                        &input_f32,
                        &mut output_f32,
                        &twiddles_f32,
                    );
                }
                for x in 0..width {
                    for y in 0..height {
                        let expected = input_f32[x + y * width] * twiddles_f32[x + y * width];
                        let actual = output_f32[y + x * height];
                        assert!(
                            (actual.re - expected.re).abs() < 1e-5
                                && (actual.im - expected.im).abs() < 1e-5,
                            "f32 mismatch at ({}, {}) for {}x{}",
                            x,
                            y,
                            width,
                            height
                        );
                    }
                }

                // Test f64
                let input_f64: Vec<Complex<f64>> = random_signal(len);
                let twiddles_f64: Vec<Complex<f64>> = random_signal(len);
                let mut output_f64 = vec![Zero::zero(); len];
                unsafe {
                    transpose_small_twiddle(
                        width,
                        height,
                        &input_f64,
                        &mut output_f64,
                        &twiddles_f64,
                    );
                }
                for x in 0..width {
                    for y in 0..height {
                        let expected = input_f64[x + y * width] * twiddles_f64[x + y * width];
                        let actual = output_f64[y + x * height];
                        assert!(
                            (actual.re - expected.re).abs() < 1e-10
                                && (actual.im - expected.im).abs() < 1e-10,
                            "f64 mismatch at ({}, {}) for {}x{}",
                            x,
                            y,
                            width,
                            height
                        );
                    }
                }
            }
        }
    }
}
