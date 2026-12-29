use core::arch::aarch64::*;

use crate::fcma::fcma_vector::{FcmaVector32, FcmaVector64};

use crate::FftDirection;

#[inline(always)]
pub(super) fn lanes_f32(values: [f32; 4]) -> FcmaVector32 {
    FcmaVector32(bytemuck::must_cast(values))
}

#[inline(always)]
pub(super) fn lanes_f64(values: [f64; 2]) -> FcmaVector64 {
    FcmaVector64(bytemuck::must_cast(values))
}

//  __  __       _   _               _________  _     _ _
// |  \/  | __ _| |_| |__           |___ /___ \| |__ (_) |_
// | |\/| |/ _` | __| '_ \   _____    |_ \ __) | '_ \| | __|
// | |  | | (_| | |_| | | | |_____|  ___) / __/| |_) | | |_
// |_|  |_|\__,_|\__|_| |_|         |____/_____|_.__/|_|\__|
//

pub struct Rotate90F32 {
    sign: FcmaVector32,
}

impl Rotate90F32 {
    #[inline(always)]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            // The FCMA instructions multiply by a complex number rather than flipping a sign bit,
            // so this is the factor to multiply the rotated value by, not a sign mask.
            sign: if direction == FftDirection::Inverse {
                lanes_f32([1.0; 4])
            } else {
                lanes_f32([-1.0; 4])
            },
        }
    }

    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate(&self, values: FcmaVector32) -> FcmaVector32 {
        let zero = vmovq_n_f32(0.0);
        FcmaVector32(vcmlaq_rot90_f32(zero, self.sign.0, values.0))
    }

    /// Rotates `values` and adds the result to `acc`, in a single instruction.
    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate_and_add(&self, acc: FcmaVector32, values: FcmaVector32) -> FcmaVector32 {
        FcmaVector32(vcmlaq_rot90_f32(acc.0, self.sign.0, values.0))
    }

    /// Rotates `values` and subtracts the result from `acc`, in a single instruction.
    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate_and_sub(&self, acc: FcmaVector32, values: FcmaVector32) -> FcmaVector32 {
        FcmaVector32(vcmlaq_rot270_f32(acc.0, self.sign.0, values.0))
    }

    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate_45(&self, values: FcmaVector32) -> FcmaVector32 {
        // rotate(values) + values
        let sum = self.rotate_and_add(values, values);
        FcmaVector32(vmulq_f32(
            sum.0,
            vmovq_n_f32(core::f32::consts::FRAC_1_SQRT_2),
        ))
    }

    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate_135(&self, values: FcmaVector32) -> FcmaVector32 {
        // values - rotate(values), which is the negated difference we are after
        let diff = self.rotate_and_sub(values, values);
        FcmaVector32(vmulq_f32(
            diff.0,
            vmovq_n_f32(-core::f32::consts::FRAC_1_SQRT_2),
        ))
    }

    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate_225(&self, values: FcmaVector32) -> FcmaVector32 {
        // rotate(values) + values
        let sum = self.rotate_and_add(values, values);
        FcmaVector32(vmulq_f32(
            sum.0,
            vmovq_n_f32(-core::f32::consts::FRAC_1_SQRT_2),
        ))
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
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate_hi(&self, values: FcmaVector32) -> FcmaVector32 {
        FcmaVector32(vcombine_f32(
            vget_low_f32(values.0),
            vreinterpret_f32_u32(veor_u32(
                vrev64_u32(vreinterpret_u32_f32(vget_high_f32(values.0))),
                vreinterpret_u32_f32(self.sign_hi),
            )),
        ))
    }
}

// Pack low (1st) complex
// left: r1.re, r1.im, r2.re, r2.im
// right: l1.re, l1.im, l2.re, l2.im
// --> r1.re, r1.im, l1.re, l1.im
#[inline(always)]
#[target_feature(enable = "neon,fcma")]
pub fn extract_lo_lo_f32(left: FcmaVector32, right: FcmaVector32) -> FcmaVector32 {
    //_mm_shuffle_ps(left, right, 0x44)
    FcmaVector32(vreinterpretq_f32_f64(vtrn1q_f64(
        vreinterpretq_f64_f32(left.0),
        vreinterpretq_f64_f32(right.0),
    )))
}

// Pack high (2nd) complex
// left: r1.re, r1.im, r2.re, r2.im
// right: l1.re, l1.im, l2.re, l2.im
// --> r2.re, r2.im, l2.re, l2.im
#[inline(always)]
#[target_feature(enable = "neon,fcma")]
pub fn extract_hi_hi_f32(left: FcmaVector32, right: FcmaVector32) -> FcmaVector32 {
    FcmaVector32(vreinterpretq_f32_f64(vtrn2q_f64(
        vreinterpretq_f64_f32(left.0),
        vreinterpretq_f64_f32(right.0),
    )))
}

// Pack low (1st) and high (2nd) complex
// left: r1.re, r1.im, r2.re, r2.im
// right: l1.re, l1.im, l2.re, l2.im
// --> r1.re, r1.im, l2.re, l2.im
#[inline(always)]
#[target_feature(enable = "neon,fcma")]
pub fn extract_lo_hi_f32(left: FcmaVector32, right: FcmaVector32) -> FcmaVector32 {
    FcmaVector32(vcombine_f32(vget_low_f32(left.0), vget_high_f32(right.0)))
}

// Pack  high (2nd) and low (1st) complex
// left: r1.re, r1.im, r2.re, r2.im
// right: l1.re, l1.im, l2.re, l2.im
// --> r2.re, r2.im, l1.re, l1.im
#[inline(always)]
#[target_feature(enable = "neon,fcma")]
pub fn extract_hi_lo_f32(left: FcmaVector32, right: FcmaVector32) -> FcmaVector32 {
    FcmaVector32(vcombine_f32(vget_high_f32(left.0), vget_low_f32(right.0)))
}

// Reverse complex
// values: a.re, a.im, b.re, b.im
// --> b.re, b.im, a.re, a.im
#[inline(always)]
#[target_feature(enable = "neon,fcma")]
pub fn reverse_complex_elements_f32(values: FcmaVector32) -> FcmaVector32 {
    FcmaVector32(vcombine_f32(
        vget_high_f32(values.0),
        vget_low_f32(values.0),
    ))
}

// Reverse complex and then negate hi complex
// values: a.re, a.im, b.re, b.im
// --> b.re, b.im, -a.re, -a.im
#[inline(always)]
#[target_feature(enable = "neon,fcma")]
pub fn reverse_complex_and_negate_hi_f32(values: FcmaVector32) -> FcmaVector32 {
    FcmaVector32(vcombine_f32(
        vget_high_f32(values.0),
        vneg_f32(vget_low_f32(values.0)),
    ))
}

// Invert sign of high (2nd) complex
// values: a.re, a.im, b.re, b.im
// -->  a.re, a.im, -b.re, -b.im
//    vcombine_f32(vget_low_f32(values), vneg_f32(vget_high_f32(values)))

// Duplicate low (1st) complex
// values: a.re, a.im, b.re, b.im
// --> a.re, a.im, a.re, a.im
#[inline(always)]
#[target_feature(enable = "neon,fcma")]
pub fn duplicate_lo_f32(values: FcmaVector32) -> FcmaVector32 {
    FcmaVector32(vreinterpretq_f32_f64(vtrn1q_f64(
        vreinterpretq_f64_f32(values.0),
        vreinterpretq_f64_f32(values.0),
    )))
}

// Duplicate high (2nd) complex
// values: a.re, a.im, b.re, b.im
// --> b.re, b.im, b.re, b.im
#[inline(always)]
#[target_feature(enable = "neon,fcma")]
pub fn duplicate_hi_f32(values: FcmaVector32) -> FcmaVector32 {
    FcmaVector32(vreinterpretq_f32_f64(vtrn2q_f64(
        vreinterpretq_f64_f32(values.0),
        vreinterpretq_f64_f32(values.0),
    )))
}

// transpose a 2x2 complex matrix given as [x0, x1], [x2, x3]
// result is [x0, x2], [x1, x3]
#[inline(always)]
#[target_feature(enable = "neon,fcma")]
pub fn transpose_complex_2x2_f32(left: FcmaVector32, right: FcmaVector32) -> [FcmaVector32; 2] {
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
    sign: FcmaVector64,
}

impl Rotate90F64 {
    #[inline(always)]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            // The FCMA instructions multiply by a complex number rather than flipping a sign bit,
            // so this is the factor to multiply the rotated value by, not a sign mask.
            sign: if direction == FftDirection::Inverse {
                lanes_f64([1.0; 2])
            } else {
                lanes_f64([-1.0; 2])
            },
        }
    }

    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate(&self, values: FcmaVector64) -> FcmaVector64 {
        let zero = vmovq_n_f64(0.0);
        FcmaVector64(vcmlaq_rot90_f64(zero, self.sign.0, values.0))
    }

    /// Rotates `values` and adds the result to `acc`, in a single instruction.
    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate_and_add(&self, acc: FcmaVector64, values: FcmaVector64) -> FcmaVector64 {
        FcmaVector64(vcmlaq_rot90_f64(acc.0, self.sign.0, values.0))
    }

    /// Rotates `values` and subtracts the result from `acc`, in a single instruction.
    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate_and_sub(&self, acc: FcmaVector64, values: FcmaVector64) -> FcmaVector64 {
        FcmaVector64(vcmlaq_rot270_f64(acc.0, self.sign.0, values.0))
    }

    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate_45(&self, values: FcmaVector64) -> FcmaVector64 {
        // rotate(values) + values
        let sum = self.rotate_and_add(values, values);
        FcmaVector64(vmulq_f64(
            sum.0,
            vmovq_n_f64(core::f64::consts::FRAC_1_SQRT_2),
        ))
    }

    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate_135(&self, values: FcmaVector64) -> FcmaVector64 {
        // values - rotate(values), which is the negated difference we are after
        let diff = self.rotate_and_sub(values, values);
        FcmaVector64(vmulq_f64(
            diff.0,
            vmovq_n_f64(-core::f64::consts::FRAC_1_SQRT_2),
        ))
    }

    #[inline(always)]
    #[target_feature(enable = "neon,fcma")]
    pub fn rotate_225(&self, values: FcmaVector64) -> FcmaVector64 {
        // rotate(values) + values
        let sum = self.rotate_and_add(values, values);
        FcmaVector64(vmulq_f64(
            sum.0,
            vmovq_n_f64(-core::f64::consts::FRAC_1_SQRT_2),
        ))
    }
}

#[cfg(test)]
mod unit_tests {
    use super::super::fcma_vector::ops;
    use super::*;
    use crate::simd::butterfly::test_kernel;
    use crate::simd::simd_vector::SimdVector;
    use num_complex::Complex;

    #[test]
    fn test_mul_complex_f64() {
        test_kernel!(fcma, {
            let right = lanes_f64([1.0, 2.0]);
            let left = lanes_f64([5.0, 7.0]);
            let res = SimdVector::mul_complex(ops(), left, right);
            let expected = lanes_f64([1.0 * 5.0 - 2.0 * 7.0, 1.0 * 7.0 + 2.0 * 5.0]);
            assert_eq!(res.to_pair(), expected.to_pair());
        });
    }

    #[test]
    fn test_mul_complex_f32() {
        test_kernel!(fcma, {
            let val1 = Complex::<f32>::new(1.0, 2.5);
            let val2 = Complex::<f32>::new(3.2, 4.75);
            let val3 = Complex::<f32>::new(5.75, 6.25);
            let val4 = Complex::<f32>::new(7.4, 8.5);

            let nbr2 = FcmaVector32::from_pair(val3, val4);
            let nbr1 = FcmaVector32::from_pair(val1, val2);
            let res = SimdVector::mul_complex(ops(), nbr1, nbr2);
            let res = res.to_pair();
            let expected = [val1 * val3, val2 * val4];
            assert_eq!(res, expected);
        });
    }

    #[test]
    fn test_pack() {
        test_kernel!(fcma, {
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
}
