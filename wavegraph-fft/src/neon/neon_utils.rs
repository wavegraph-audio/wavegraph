use super::neon_vector::ops;
use crate::simd::simd_array::{SimdComplexArray, SimdComplexArrayMut};
use crate::simd::simd_vector::SimdVector;
use crate::{FftDirection, FftNum};
use core::arch::aarch64::*;
use num_complex::Complex;

#[inline(always)]
pub(super) fn lanes_f32(values: [f32; 4]) -> float32x4_t {
    bytemuck::must_cast(values)
}

#[inline(always)]
pub(super) fn lanes_f64(values: [f64; 2]) -> float64x2_t {
    bytemuck::must_cast(values)
}

//  __  __       _   _               _________  _     _ _
// |  \/  | __ _| |_| |__           |___ /___ \| |__ (_) |_
// | |\/| |/ _` | __| '_ \   _____    |_ \ __) | '_ \| | __|
// | |  | | (_| | |_| | | | |_____|  ___) / __/| |_) | | |_
// |_|  |_|\__,_|\__|_| |_|         |____/_____|_.__/|_|\__|
//

pub struct Rotate90F32 {
    sign: float32x4_t,
}

impl Rotate90F32 {
    #[inline(always)]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            sign: if direction == FftDirection::Inverse {
                lanes_f32([-1.0, 1.0, -1.0, 1.0])
            } else {
                lanes_f32([1.0, -1.0, 1.0, -1.0])
            },
        }
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate_and_add(&self, acc: float32x4_t, values: float32x4_t) -> float32x4_t {
        vfmaq_f32(acc, vrev64q_f32(values), self.sign)
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate_and_sub(&self, acc: float32x4_t, values: float32x4_t) -> float32x4_t {
        vfmsq_f32(acc, vrev64q_f32(values), self.sign)
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate(&self, values: float32x4_t) -> float32x4_t {
        vmulq_f32(self.sign, vrev64q_f32(values))
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate_45(&self, values: float32x4_t) -> float32x4_t {
        let sum = self.rotate_and_add(values, values);
        vmulq_f32(sum, vmovq_n_f32(core::f32::consts::FRAC_1_SQRT_2))
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate_135(&self, values: float32x4_t) -> float32x4_t {
        let diff = self.rotate_and_sub(values, values);
        vmulq_f32(diff, vmovq_n_f32(-core::f32::consts::FRAC_1_SQRT_2))
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate_225(&self, values: float32x4_t) -> float32x4_t {
        let sum = self.rotate_and_add(values, values);
        vmulq_f32(sum, vmovq_n_f32(-core::f32::consts::FRAC_1_SQRT_2))
    }
}

pub struct Rotate90HiF32 {
    sign_hi: float32x2_t,
}

impl Rotate90HiF32 {
    #[inline(always)]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            sign_hi: if direction == FftDirection::Inverse {
                bytemuck::must_cast([-0.0f32, 0.0])
            } else {
                bytemuck::must_cast([0.0f32, -0.0])
            },
        }
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate_hi(&self, values: float32x4_t) -> float32x4_t {
        vcombine_f32(
            vget_low_f32(values),
            vreinterpret_f32_u32(veor_u32(
                vrev64_u32(vreinterpret_u32_f32(vget_high_f32(values))),
                vreinterpret_u32_f32(self.sign_hi),
            )),
        )
    }
}

// Pack low (1st) complex
// left: r1.re, r1.im, r2.re, r2.im
// right: l1.re, l1.im, l2.re, l2.im
// --> r1.re, r1.im, l1.re, l1.im
#[inline(always)]
#[target_feature(enable = "neon")]
pub fn extract_lo_lo_f32(left: float32x4_t, right: float32x4_t) -> float32x4_t {
    //_mm_shuffle_ps(left, right, 0x44)
    vreinterpretq_f32_f64(vtrn1q_f64(
        vreinterpretq_f64_f32(left),
        vreinterpretq_f64_f32(right),
    ))
}

// Pack high (2nd) complex
// left: r1.re, r1.im, r2.re, r2.im
// right: l1.re, l1.im, l2.re, l2.im
// --> r2.re, r2.im, l2.re, l2.im
#[inline(always)]
#[target_feature(enable = "neon")]
pub fn extract_hi_hi_f32(left: float32x4_t, right: float32x4_t) -> float32x4_t {
    vreinterpretq_f32_f64(vtrn2q_f64(
        vreinterpretq_f64_f32(left),
        vreinterpretq_f64_f32(right),
    ))
}

// Pack low (1st) and high (2nd) complex
// left: r1.re, r1.im, r2.re, r2.im
// right: l1.re, l1.im, l2.re, l2.im
// --> r1.re, r1.im, l2.re, l2.im
#[inline(always)]
#[target_feature(enable = "neon")]
pub fn extract_lo_hi_f32(left: float32x4_t, right: float32x4_t) -> float32x4_t {
    vcombine_f32(vget_low_f32(left), vget_high_f32(right))
}

// Pack  high (2nd) and low (1st) complex
// left: r1.re, r1.im, r2.re, r2.im
// right: l1.re, l1.im, l2.re, l2.im
// --> r2.re, r2.im, l1.re, l1.im
#[inline(always)]
#[target_feature(enable = "neon")]
pub fn extract_hi_lo_f32(left: float32x4_t, right: float32x4_t) -> float32x4_t {
    vcombine_f32(vget_high_f32(left), vget_low_f32(right))
}

// Reverse complex
// values: a.re, a.im, b.re, b.im
// --> b.re, b.im, a.re, a.im
#[inline(always)]
#[target_feature(enable = "neon")]
pub fn reverse_complex_elements_f32(values: float32x4_t) -> float32x4_t {
    vcombine_f32(vget_high_f32(values), vget_low_f32(values))
}

// Reverse complex and then negate hi complex
// values: a.re, a.im, b.re, b.im
// --> b.re, b.im, -a.re, -a.im
#[inline(always)]
#[target_feature(enable = "neon")]
pub fn reverse_complex_and_negate_hi_f32(values: float32x4_t) -> float32x4_t {
    vcombine_f32(vget_high_f32(values), vneg_f32(vget_low_f32(values)))
}

// Invert sign of high (2nd) complex
// values: a.re, a.im, b.re, b.im
// -->  a.re, a.im, -b.re, -b.im
//    vcombine_f32(vget_low_f32(values), vneg_f32(vget_high_f32(values)))

// Duplicate low (1st) complex
// values: a.re, a.im, b.re, b.im
// --> a.re, a.im, a.re, a.im
#[inline(always)]
#[target_feature(enable = "neon")]
pub fn duplicate_lo_f32(values: float32x4_t) -> float32x4_t {
    vreinterpretq_f32_f64(vtrn1q_f64(
        vreinterpretq_f64_f32(values),
        vreinterpretq_f64_f32(values),
    ))
}

// Duplicate high (2nd) complex
// values: a.re, a.im, b.re, b.im
// --> b.re, b.im, b.re, b.im
#[inline(always)]
#[target_feature(enable = "neon")]
pub fn duplicate_hi_f32(values: float32x4_t) -> float32x4_t {
    vreinterpretq_f32_f64(vtrn2q_f64(
        vreinterpretq_f64_f32(values),
        vreinterpretq_f64_f32(values),
    ))
}

// Transpose a 2x2 complex f32 matrix in NEON registers:
// left:  [a0.re, a0.im, a1.re, a1.im] (row 0: a0 = col 0, a1 = col 1)
// right: [b0.re, b0.im, b1.re, b1.im] (row 1: b0 = col 0, b1 = col 1)
// Returns:
// [0]: [a0.re, a0.im, b0.re, b0.im] (col 0: a0 = row 0, b0 = row 1)
// [1]: [a1.re, a1.im, b1.re, b1.im] (col 1: a1 = row 0, b1 = row 1)
#[inline(always)]
#[target_feature(enable = "neon")]
pub fn transpose_complex_2x2_f32(left: float32x4_t, right: float32x4_t) -> [float32x4_t; 2] {
    let temp02 = extract_lo_lo_f32(left, right);
    let temp13 = extract_hi_hi_f32(left, right);
    [temp02, temp13]
}

//  __  __       _   _                __   _  _   _     _ _
// |  \/  | __ _| |_| |__            / /_ | || | | |__ (_) |_
// | |\/| |/ _` | __| '_ \   _____  | '_ \| || |_| '_ \| | __|
// | |  | | (_| | |_| | | | |_____| | (_) |__   _| |_) | | |_
// |_|  |_|\__,_|\__|_| |_|          \___/   |_| |_.__/|_|\__|
//

pub(crate) struct Rotate90F64 {
    sign: float64x2_t,
}

impl Rotate90F64 {
    #[inline(always)]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            sign: if direction == FftDirection::Inverse {
                lanes_f64([-1.0, 1.0])
            } else {
                lanes_f64([1.0, -1.0])
            },
        }
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate_and_add(&self, acc: float64x2_t, values: float64x2_t) -> float64x2_t {
        vfmaq_f64(acc, vextq_f64(values, values, 1), self.sign)
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate_and_sub(&self, acc: float64x2_t, values: float64x2_t) -> float64x2_t {
        vfmsq_f64(acc, vextq_f64(values, values, 1), self.sign)
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate(&self, values: float64x2_t) -> float64x2_t {
        vmulq_f64(self.sign, vextq_f64(values, values, 1))
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate_45(&self, values: float64x2_t) -> float64x2_t {
        let sum = self.rotate_and_add(values, values);
        vmulq_f64(sum, vmovq_n_f64(core::f64::consts::FRAC_1_SQRT_2))
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate_135(&self, values: float64x2_t) -> float64x2_t {
        let diff = self.rotate_and_sub(values, values);
        vmulq_f64(diff, vmovq_n_f64(-core::f64::consts::FRAC_1_SQRT_2))
    }

    #[inline(always)]
    #[target_feature(enable = "neon")]
    pub fn rotate_225(&self, values: float64x2_t) -> float64x2_t {
        let sum = self.rotate_and_add(values, values);
        vmulq_f64(sum, vmovq_n_f64(-core::f64::consts::FRAC_1_SQRT_2))
    }
}

/// Fused complex twiddle multiplication and matrix transpose for small f64 sizes.
///
/// Computes `output[y + x * height] = input[x + y * width] * twiddles[x + y * width]`.
/// Processes 2x2 complex blocks with NEON SIMD vector instructions,
/// followed by remainder column and row handling.
#[inline(always)]
#[target_feature(enable = "neon")]
pub fn transpose_small_twiddle_f64(
    input: impl SimdComplexArray<float64x2_t>,
    mut output: impl SimdComplexArrayMut<float64x2_t>,
    twiddles: impl SimdComplexArray<float64x2_t>,
    width: usize,
    height: usize,
) {
    // Loop 1: process 2 rows at a time
    let mut y = 0;
    while y + 2 <= height {
        let in_r0 = y * width;
        let in_r1 = (y + 1) * width;

        // Loop 2: process 2 columns at a time (2x2 complex block)
        let mut x = 0;
        while x + 2 <= width {
            let out_c0 = y + x * height;
            let out_c1 = y + (x + 1) * height;

            let a0 = input.load(in_r0 + x);
            let tw_a0 = twiddles.load(in_r0 + x);
            let a1 = input.load(in_r0 + x + 1);
            let tw_a1 = twiddles.load(in_r0 + x + 1);

            let b0 = input.load(in_r1 + x);
            let tw_b0 = twiddles.load(in_r1 + x);
            let b1 = input.load(in_r1 + x + 1);
            let tw_b1 = twiddles.load(in_r1 + x + 1);

            let res_a0 = SimdVector::mul_complex(ops(), a0, tw_a0);
            let res_a1 = SimdVector::mul_complex(ops(), a1, tw_a1);
            let res_b0 = SimdVector::mul_complex(ops(), b0, tw_b0);
            let res_b1 = SimdVector::mul_complex(ops(), b1, tw_b1);

            output.store(res_a0, out_c0);
            output.store(res_b0, out_c0 + 1);
            output.store(res_a1, out_c1);
            output.store(res_b1, out_c1 + 1);

            x += 2;
        }

        // Remainder column when width is odd (2 rows x 1 column)
        if x < width {
            let out_c0 = y + x * height;

            let a0 = input.load(in_r0 + x);
            let tw_a0 = twiddles.load(in_r0 + x);
            let b0 = input.load(in_r1 + x);
            let tw_b0 = twiddles.load(in_r1 + x);

            let res_a0 = SimdVector::mul_complex(ops(), a0, tw_a0);
            let res_b0 = SimdVector::mul_complex(ops(), b0, tw_b0);

            output.store(res_a0, out_c0);
            output.store(res_b0, out_c0 + 1);
        }

        y += 2;
    }

    // Remainder row when height is odd (1 row x width columns)
    if y < height {
        let in_r = y * width;
        for x in 0..width {
            let in_idx = in_r + x;
            let out_idx = y + x * height;
            let a = input.load(in_idx);
            let tw = twiddles.load(in_idx);
            let res = SimdVector::mul_complex(ops(), a, tw);
            output.store(res, out_idx);
        }
    }
}

/// Fused complex twiddle multiplication and matrix transpose for small f32 sizes.
///
/// Computes `output[y + x * height] = input[x + y * width] * twiddles[x + y * width]`.
/// Processes 2x2 complex blocks with NEON SIMD vector instructions,
/// followed by remainder column and row handling.
#[inline(always)]
#[target_feature(enable = "neon")]
pub fn transpose_small_twiddle_f32(
    input: impl SimdComplexArray<float32x4_t>,
    mut output: impl SimdComplexArrayMut<float32x4_t>,
    twiddles: impl SimdComplexArray<float32x4_t>,
    width: usize,
    height: usize,
) {
    // Loop 1: process 2 rows at a time
    let mut y = 0;
    while y + 2 <= height {
        let in_r0 = y * width;
        let in_r1 = (y + 1) * width;

        // Loop 2: process 2 columns at a time (2x2 complex block)
        let mut x = 0;
        while x + 2 <= width {
            let out_c0 = y + x * height;
            let out_c1 = y + (x + 1) * height;

            let row0 = input.load(in_r0 + x);
            let tw_row0 = twiddles.load(in_r0 + x);
            let row1 = input.load(in_r1 + x);
            let tw_row1 = twiddles.load(in_r1 + x);

            let res0 = SimdVector::mul_complex(ops(), row0, tw_row0);
            let res1 = SimdVector::mul_complex(ops(), row1, tw_row1);

            let [col0, col1] = transpose_complex_2x2_f32(res0, res1);

            output.store(col0, out_c0);
            output.store(col1, out_c1);

            x += 2;
        }

        // Remainder column when width is odd (2 rows x 1 column)
        if x < width {
            let out_c0 = y + x * height;

            let a0 = vget_low_f32(input.load1_lo(in_r0 + x));
            let b0 = vget_low_f32(input.load1_lo(in_r1 + x));
            let val = vcombine_f32(a0, b0);

            let tw_a0 = vget_low_f32(twiddles.load1_lo(in_r0 + x));
            let tw_b0 = vget_low_f32(twiddles.load1_lo(in_r1 + x));
            let tw = vcombine_f32(tw_a0, tw_b0);

            let res = SimdVector::mul_complex(ops(), val, tw);

            output.store(res, out_c0);
        }

        y += 2;
    }

    // Remainder row when height is odd (1 row x width columns)
    if y < height {
        let in_r = y * width;
        for x in 0..width {
            let in_idx = in_r + x;
            let out_idx = y + x * height;
            let a = input.load1_lo(in_idx);
            let tw = twiddles.load1_lo(in_idx);
            let res = SimdVector::mul_complex(ops(), a, tw);
            output.store1_lo(res, out_idx);
        }
    }
}

// The scalar mixed-radix planner can also reach this function.
pub(crate) fn try_transpose_small_twiddle<T: FftNum>(
    width: usize,
    height: usize,
    input: &[Complex<T>],
    output: &mut [Complex<T>],
    twiddles: &[Complex<T>],
) -> bool {
    if !crate::cpu::neon() {
        return false;
    }
    // SAFETY: The CPU check above establishes the only required feature.
    unsafe { transpose_small_twiddle(width, height, input, output, twiddles) }
}

#[target_feature(enable = "neon")]
fn transpose_small_twiddle<T: FftNum>(
    width: usize,
    height: usize,
    input: &[Complex<T>],
    output: &mut [Complex<T>],
    twiddles: &[Complex<T>],
) -> bool {
    let len = width.checked_mul(height).expect("valid matrix dimensions");
    assert!(input.len() >= len && output.len() >= len && twiddles.len() >= len);

    use core::any::TypeId;
    if TypeId::of::<T>() == TypeId::of::<f64>() {
        let input: &[Complex<f64>] = crate::array_utils::workaround_transmute(input);
        let output: &mut [Complex<f64>] = crate::array_utils::workaround_transmute_mut(output);
        let twiddles: &[Complex<f64>] = crate::array_utils::workaround_transmute(twiddles);
        transpose_small_twiddle_f64(input, output, twiddles, width, height);
        return true;
    } else if TypeId::of::<T>() == TypeId::of::<f32>() {
        let input: &[Complex<f32>] = crate::array_utils::workaround_transmute(input);
        let output: &mut [Complex<f32>] = crate::array_utils::workaround_transmute_mut(output);
        let twiddles: &[Complex<f32>] = crate::array_utils::workaround_transmute(twiddles);
        transpose_small_twiddle_f32(input, output, twiddles, width, height);
        return true;
    }
    false
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::simd::butterfly::test_kernel;
    use crate::simd::simd_vector::SimdVector;
    use alloc::vec::Vec;
    use num_complex::Complex;

    #[test]
    fn test_mul_complex_f64() {
        test_kernel!(neon, {
            let right = lanes_f64([1.0, 2.0]);
            let left = lanes_f64([5.0, 7.0]);
            let res = SimdVector::mul_complex(ops(), left, right);
            let expected = lanes_f64([1.0 * 5.0 - 2.0 * 7.0, 1.0 * 7.0 + 2.0 * 5.0]);
            assert_eq!(res.to_pair(), expected.to_pair());
        });
    }

    #[test]
    fn test_mul_complex_f32() {
        test_kernel!(neon, {
            let val1 = Complex::<f32>::new(1.0, 2.5);
            let val2 = Complex::<f32>::new(3.2, 4.75);
            let val3 = Complex::<f32>::new(5.75, 6.25);
            let val4 = Complex::<f32>::new(7.4, 8.5);

            let nbr2 = float32x4_t::from_pair(val3, val4);
            let nbr1 = float32x4_t::from_pair(val1, val2);
            let res = SimdVector::mul_complex(ops(), nbr1, nbr2);
            let res = res.to_pair();
            let expected = [val1 * val3, val2 * val4];
            assert_eq!(res, expected);
        });
    }

    #[test]
    fn test_pack() {
        test_kernel!(neon, {
            let nbr2 = lanes_f32([5.0, 6.0, 7.0, 8.0]);
            let nbr1 = lanes_f32([1.0, 2.0, 3.0, 4.0]);
            let first = extract_lo_lo_f32(nbr1, nbr2);
            let second = extract_hi_hi_f32(nbr1, nbr2);
            let first = first.to_pair();
            let second = second.to_pair();
            let first_expected = [Complex::new(1.0, 2.0), Complex::new(5.0, 6.0)];
            let second_expected = [Complex::new(3.0, 4.0), Complex::new(7.0, 8.0)];
            assert_eq!(first, first_expected);
            assert_eq!(second, second_expected);
        });
    }

    #[test]
    fn test_transpose_small_twiddle_neon() {
        test_kernel!(neon, {
            use num_traits::Zero;
            for width in [1, 2, 3, 4, 5, 7, 8, 16, 31, 32, 33] {
                for height in [1, 2, 3, 4, 5, 7, 8, 16, 31, 32, 33] {
                    let len = width * height;

                    // f32
                    let input_f32: Vec<Complex<f32>> = (0..len)
                        .map(|i| Complex::new((i % 7) as f32, (i % 5) as f32))
                        .collect();
                    let twiddles_f32: Vec<Complex<f32>> = (0..len)
                        .map(|i| Complex::new((i % 3) as f32, (i % 4) as f32))
                        .collect();
                    let mut out_f32 = vec![Complex::zero(); len];

                    transpose_small_twiddle(width, height, &input_f32, &mut out_f32, &twiddles_f32);

                    for y in 0..height {
                        for x in 0..width {
                            let expected = input_f32[x + y * width] * twiddles_f32[x + y * width];
                            let actual = out_f32[y + x * height];
                            assert!(
                                (actual.re - expected.re).abs() < 1e-5
                                    && (actual.im - expected.im).abs() < 1e-5,
                                "f32 twiddle mismatch at ({}, {}) for {}x{}: expected {:?}, got {:?}",
                                x,
                                y,
                                width,
                                height,
                                expected,
                                actual
                            );
                        }
                    }

                    // f64
                    let input_f64: Vec<Complex<f64>> = (0..len)
                        .map(|i| Complex::new((i % 7) as f64, (i % 5) as f64))
                        .collect();
                    let twiddles_f64: Vec<Complex<f64>> = (0..len)
                        .map(|i| Complex::new((i % 3) as f64, (i % 4) as f64))
                        .collect();
                    let mut out_f64 = vec![Complex::zero(); len];

                    transpose_small_twiddle(width, height, &input_f64, &mut out_f64, &twiddles_f64);

                    for y in 0..height {
                        for x in 0..width {
                            let expected = input_f64[x + y * width] * twiddles_f64[x + y * width];
                            let actual = out_f64[y + x * height];
                            assert!(
                                (actual.re - expected.re).abs() < 1e-10
                                    && (actual.im - expected.im).abs() < 1e-10,
                                "f64 twiddle mismatch at ({}, {}) for {}x{}: expected {:?}, got {:?}",
                                x,
                                y,
                                width,
                                height,
                                expected,
                                actual
                            );
                        }
                    }
                }
            }
        });
    }
}
