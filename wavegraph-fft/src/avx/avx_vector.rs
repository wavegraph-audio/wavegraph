/// Safe trait methods cannot carry target features. They take a
/// zero-sized proof of AVX and FMA support from the calling kernel.
/// Only feature-gated code can construct the proof.
mod features {
    #[derive(Clone, Copy)]
    pub struct Avx(());

    #[inline(always)]
    #[target_feature(enable = "avx,fma")]
    pub fn avx() -> Avx {
        Avx(())
    }
}
pub use features::{Avx, avx};

use core::arch::x86_64::*;
use core::fmt::Debug;
use core::ops::{Deref, DerefMut};

use num_complex::Complex;

use crate::{FftDirection, array_utils::DoubleBuf, twiddles};

use super::AvxNum;

#[inline]
fn mixedradix_twiddles<T: AvxNum, const N: usize>(
    x: usize,
    y: usize,
    len: usize,
    direction: FftDirection,
) -> [Complex<T>; N] {
    // In row y, lane i represents column x + i, so its exponent is
    // y * (x + i). The final vector may include padded columns.
    core::array::from_fn(|i| {
        let exponent = x
            .checked_add(i)
            .and_then(|column| y.checked_mul(column))
            .expect("Mixed-radix twiddle exponent must fit usize");
        twiddles::compute_twiddle(exponent, len, direction)
    })
}

/// A SIMD vector of complex numbers, stored with the real values and imaginary values interleaved.
/// Implemented for __m128, __m128d, __m256, __m256d, but these all require the AVX instruction set.
///
/// The goal of this trait is to reduce code duplication by letting code be generic over the vector type
pub trait AvxVector: Copy + Debug + Send + Sync {
    const COMPLEX_PER_VECTOR: usize;

    // useful constants
    fn zero(avx: Avx) -> Self;
    fn half_root2(avx: Avx) -> Self; // an entire vector filled with 1 / sqrt(2)

    // Basic operations that map directly to 1-2 AVX intrinsics
    fn add(avx: Avx, left: Self, right: Self) -> Self;
    fn sub(avx: Avx, left: Self, right: Self) -> Self;
    fn xor(avx: Avx, left: Self, right: Self) -> Self;
    fn neg(self, avx: Avx) -> Self;
    fn mul(avx: Avx, left: Self, right: Self) -> Self;
    fn fmadd(avx: Avx, left: Self, right: Self, add: Self) -> Self;
    fn fnmadd(avx: Avx, left: Self, right: Self, add: Self) -> Self;
    fn fmaddsub(avx: Avx, left: Self, right: Self, add: Self) -> Self;
    fn fmsubadd(avx: Avx, left: Self, right: Self, add: Self) -> Self;

    // More basic operations that end up being implemented in 1-2 intrinsics, but unlike the ones above, these have higher-level meaning than just arithmetic
    /// Swap each real number with its corresponding imaginary number
    fn swap_complex_components(self, avx: Avx) -> Self;

    /// first return is the reals duplicated into the imaginaries, second return is the imaginaries duplicated into the reals
    fn duplicate_complex_components(self, avx: Avx) -> (Self, Self);

    /// Reverse the order of complex numbers in the vector, so that the last is the first and the first is the last
    fn reverse_complex_elements(self, avx: Avx) -> Self;

    /// Copies the even elements of rows[1] into the corresponding odd elements of rows[0] and returns the result.
    fn unpacklo_complex(avx: Avx, rows: [Self; 2]) -> Self;
    /// Copies the odd elements of rows[0] into the corresponding even elements of rows[1] and returns the result.
    fn unpackhi_complex(avx: Avx, rows: [Self; 2]) -> Self;

    #[inline(always)]
    fn unpack_complex(avx: Avx, rows: [Self; 2]) -> [Self; 2] {
        [
            Self::unpacklo_complex(avx, rows),
            Self::unpackhi_complex(avx, rows),
        ]
    }

    /// Fill a vector by computing a twiddle factor and repeating it across the whole vector
    fn broadcast_twiddle(avx: Avx, index: usize, len: usize, direction: FftDirection) -> Self;

    /// create a Rotator90 instance to rotate complex numbers either 90 or 270 degrees, based on the value of `inverse`
    fn make_rotation90(avx: Avx, direction: FftDirection) -> Rotation90<Self>;

    /// Generates a chunk of twiddle factors starting at (X,Y) and incrementing X `COMPLEX_PER_VECTOR` times.
    /// The result will be [twiddle(x*y, len), twiddle((x+1)*y, len), twiddle((x+2)*y, len), ...] for as many complex numbers fit in a vector
    fn make_mixedradix_twiddle_chunk(
        avx: Avx,
        x: usize,
        y: usize,
        len: usize,
        direction: FftDirection,
    ) -> Self;

    /// Packed transposes. Used by mixed radix. These all take a NxC array, where C is COMPLEX_PER_VECTOR, and transpose it to a CxN array.
    /// But they also pack the result into as few vectors as possible, with the goal of writing the transposed data out contiguously.
    fn transpose2_packed(avx: Avx, rows: [Self; 2]) -> [Self; 2];
    fn transpose3_packed(avx: Avx, rows: [Self; 3]) -> [Self; 3];
    fn transpose4_packed(avx: Avx, rows: [Self; 4]) -> [Self; 4];
    fn transpose5_packed(avx: Avx, rows: [Self; 5]) -> [Self; 5];
    fn transpose6_packed(avx: Avx, rows: [Self; 6]) -> [Self; 6];
    fn transpose7_packed(avx: Avx, rows: [Self; 7]) -> [Self; 7];
    fn transpose8_packed(avx: Avx, rows: [Self; 8]) -> [Self; 8];
    fn transpose9_packed(avx: Avx, rows: [Self; 9]) -> [Self; 9];
    fn transpose11_packed(avx: Avx, rows: [Self; 11]) -> [Self; 11];
    fn transpose12_packed(avx: Avx, rows: [Self; 12]) -> [Self; 12];
    fn transpose16_packed(avx: Avx, rows: [Self; 16]) -> [Self; 16];

    /// Pairwise multiply the complex numbers in `left` with the complex numbers in `right`.
    #[inline(always)]
    fn mul_complex(avx: Avx, left: Self, right: Self) -> Self {
        // Extract the real and imaginary components from left into 2 separate registers
        let (left_real, left_imag) = Self::duplicate_complex_components(left, avx);

        // create a shuffled version of right where the imaginary values are swapped with the reals
        let right_shuffled = Self::swap_complex_components(right, avx);

        // multiply our duplicated imaginary left vector by our shuffled right vector. that will give us the right side of the traditional complex multiplication formula
        let output_right = Self::mul(avx, left_imag, right_shuffled);

        // use a FMA instruction to multiply together left side of the complex multiplication formula, then alternatingly add and subtract the left side from the right
        Self::fmaddsub(avx, left_real, right, output_right)
    }

    #[inline(always)]
    fn rotate90(self, avx: Avx, rotation: Rotation90<Self>) -> Self {
        // Use the pre-computed vector stored in the Rotation90 instance to negate either the reals or imaginaries
        let negated = Self::xor(avx, self, rotation.0);

        // Our goal is to swap the reals with the imaginaries, then negate either the reals or the imaginaries, based on whether we're an inverse or not
        Self::swap_complex_components(negated, avx)
    }

    #[inline(always)]
    fn column_butterfly2(avx: Avx, rows: [Self; 2]) -> [Self; 2] {
        [
            Self::add(avx, rows[0], rows[1]),
            Self::sub(avx, rows[0], rows[1]),
        ]
    }

    #[inline(always)]
    fn column_butterfly3(avx: Avx, rows: [Self; 3], twiddles: Self) -> [Self; 3] {
        // This algorithm is derived directly from the definition of the Dft of size 3
        // We'd theoretically have to do 4 complex multiplications, but all of the twiddles we'd be multiplying by are conjugates of each other
        // By doing some algebra to expand the complex multiplications and factor out the multiplications, we get this

        let [mut mid1, mid2] = Self::column_butterfly2(avx, [rows[1], rows[2]]);
        let output0 = Self::add(avx, rows[0], mid1);

        let (twiddle_real, twiddle_imag) = Self::duplicate_complex_components(twiddles, avx);

        mid1 = Self::fmadd(avx, mid1, twiddle_real, rows[0]);

        let rotation = Self::make_rotation90(avx, FftDirection::Inverse);
        let mid2_rotated = Self::rotate90(mid2, avx, rotation);

        let output1 = Self::fmadd(avx, mid2_rotated, twiddle_imag, mid1);
        let output2 = Self::fnmadd(avx, mid2_rotated, twiddle_imag, mid1);

        [output0, output1, output2]
    }

    #[inline(always)]
    fn column_butterfly4(avx: Avx, rows: [Self; 4], rotation: Rotation90<Self>) -> [Self; 4] {
        // Algorithm: 2x2 mixed radix

        // Perform the first set of size-2 FFTs.
        let [mid0, mid2] = Self::column_butterfly2(avx, [rows[0], rows[2]]);
        let [mid1, mid3] = Self::column_butterfly2(avx, [rows[1], rows[3]]);

        // Apply twiddle factors (in this case just a rotation)
        let mid3_rotated = mid3.rotate90(avx, rotation);

        // Transpose the data and do size-2 FFTs down the columns
        let [output0, output1] = Self::column_butterfly2(avx, [mid0, mid1]);
        let [output2, output3] = Self::column_butterfly2(avx, [mid2, mid3_rotated]);

        // Swap outputs 1 and 2 in the output to do a square transpose
        [output0, output2, output1, output3]
    }

    #[inline(always)]
    fn column_butterfly5(avx: Avx, rows: [Self; 5], twiddles: [Self; 2]) -> [Self; 5] {
        // This algorithm is derived directly from the definition of the Dft of size 5
        // We'd theoretically have to do 16 complex multiplications for the Dft, but many of the twiddles we'd be multiplying by are conjugates of each other
        // By doing some algebra to expand the complex multiplications and factor out the real multiplications, we get this faster formula where we only do the equivalent of 4 multiplications

        // do some prep work before we can start applying twiddle factors
        let [sum1, diff4] = Self::column_butterfly2(avx, [rows[1], rows[4]]);
        let [sum2, diff3] = Self::column_butterfly2(avx, [rows[2], rows[3]]);

        let rotation = Self::make_rotation90(avx, FftDirection::Inverse);
        let rotated4 = Self::rotate90(diff4, avx, rotation);
        let rotated3 = Self::rotate90(diff3, avx, rotation);

        // to compute the first output, compute the sum of all elements. sum1 and sum2 already have the sum of 1+4 and 2+3 respectively, so if we add them, we'll get the sum of all 4
        let sum1234 = Self::add(avx, sum1, sum2);
        let output0 = Self::add(avx, rows[0], sum1234);

        // apply twiddle factors
        let (twiddles0_re, twiddles0_im) = Self::duplicate_complex_components(twiddles[0], avx);
        let (twiddles1_re, twiddles1_im) = Self::duplicate_complex_components(twiddles[1], avx);

        let twiddled1_mid = Self::fmadd(avx, twiddles0_re, sum1, rows[0]);
        let twiddled2_mid = Self::fmadd(avx, twiddles1_re, sum1, rows[0]);
        let twiddled3_mid = Self::mul(avx, twiddles1_im, rotated4);
        let twiddled4_mid = Self::mul(avx, twiddles0_im, rotated4);

        let twiddled1 = Self::fmadd(avx, twiddles1_re, sum2, twiddled1_mid);
        let twiddled2 = Self::fmadd(avx, twiddles0_re, sum2, twiddled2_mid);
        let twiddled3 = Self::fnmadd(avx, twiddles0_im, rotated3, twiddled3_mid); // fnmadd instead of fmadd because we're actually re-using twiddle0 here. remember that this algorithm is all about factoring out conjugated multiplications -- this negation of the twiddle0 imaginaries is a reflection of one of those conugations
        let twiddled4 = Self::fmadd(avx, twiddles1_im, rotated3, twiddled4_mid);

        // Post-processing to mix the twiddle factors between the rest of the output
        let [output1, output4] = Self::column_butterfly2(avx, [twiddled1, twiddled4]);
        let [output2, output3] = Self::column_butterfly2(avx, [twiddled2, twiddled3]);

        [output0, output1, output2, output3, output4]
    }

    #[inline(always)]
    fn column_butterfly7(avx: Avx, rows: [Self; 7], twiddles: [Self; 3]) -> [Self; 7] {
        // This algorithm is derived directly from the definition of the Dft of size 7
        // We'd theoretically have to do 36 complex multiplications for the Dft, but many of the twiddles we'd be multiplying by are conjugates of each other
        // By doing some algebra to expand the complex multiplications and factor out the real multiplications, we get this faster formula where we only do the equivalent of 9 multiplications

        // do some prep work before we can start applying twiddle factors
        let [sum1, diff6] = Self::column_butterfly2(avx, [rows[1], rows[6]]);
        let [sum2, diff5] = Self::column_butterfly2(avx, [rows[2], rows[5]]);
        let [sum3, diff4] = Self::column_butterfly2(avx, [rows[3], rows[4]]);

        let rotation = Self::make_rotation90(avx, FftDirection::Inverse);
        let rotated4 = Self::rotate90(diff4, avx, rotation);
        let rotated5 = Self::rotate90(diff5, avx, rotation);
        let rotated6 = Self::rotate90(diff6, avx, rotation);

        // to compute the first output, compute the sum of all elements. sum1, sum2, and sum3 already have the sum of 1+6 and 2+5 and 3+4 respectively, so if we add them, we'll get the sum of all 6
        let output0_left = Self::add(avx, sum1, sum2);
        let output0_right = Self::add(avx, sum3, rows[0]);
        let output0 = Self::add(avx, output0_left, output0_right);

        // apply twiddle factors. This is probably pushing the limit of how much we should do with this technique.
        // We probably shouldn't do a size-11 FFT with this technique, for example, because this block of multiplies would grow quadratically
        let (twiddles0_re, twiddles0_im) = Self::duplicate_complex_components(twiddles[0], avx);
        let (twiddles1_re, twiddles1_im) = Self::duplicate_complex_components(twiddles[1], avx);
        let (twiddles2_re, twiddles2_im) = Self::duplicate_complex_components(twiddles[2], avx);

        // Let's do a plain 7-point Dft
        // | X0 |   | W0  W0  W0  W0  W0  W0  W0  |   | x0 |
        // | X1 |   | W0  W1  W2  W3  W4  W5  W6  |   | x1 |
        // | X2 |   | W0  W2  W4  W6  W8  W10 W12 |   | x2 |
        // | X3 |   | W0  W3  W6  W9  W12 W15 W18 |   | x3 |
        // | X4 |   | W0  W4  W8  W12 W16 W20 W24 |   | x4 |
        // | X5 |   | W0  W5  W10 W15 W20 W25 W30 |   | x5 |
        // | X6 |   | W0  W6  W12 W18 W24 W30 W36 |   | x6 |
        // where Wn = exp(-2*pi*n/7) for a forward transform, and exp(+2*pi*n/7) for an inverse.

        // Next, take advantage of the fact that twiddle factor indexes for a size-7 Dft are cyclical mod 7
        // | X0 |   | W0  W0  W0  W0  W0  W0  W0  |   | x0 |
        // | X1 |   | W0  W1  W2  W3  W4  W5  W6  |   | x1 |
        // | X2 |   | W0  W2  W4  W6  W1  W3  W5  |   | x2 |
        // | X3 |   | W0  W3  W6  W2  W5  W1  W4  |   | x3 |
        // | X4 |   | W0  W4  W1  W5  W2  W6  W3  |   | x4 |
        // | X5 |   | W0  W5  W3  W1  W6  W4  W2  |   | x5 |
        // | X6 |   | W0  W6  W5  W4  W3  W2  W1  |   | x6 |

        // Finally, take advantage of the fact that for a size-7 Dft,
        // twiddles 4 through 6 are conjugates of twiddes 3 through 0 (Asterisk marks conjugates)
        // | X0 |   | W0  W0  W0  W0  W0  W0  W0  |   | x0 |
        // | X1 |   | W0  W1  W2  W3  W3* W2* W1* |   | x1 |
        // | X2 |   | W0  W2  W3* W1* W1  W3  W2* |   | x2 |
        // | X3 |   | W0  W3  W1* W2  W2* W1  W3* |   | x3 |
        // | X4 |   | W0  W3* W1  W2* W2  W1* W3  |   | x4 |
        // | X5 |   | W0  W2* W3  W1  W1* W3* W2  |   | x5 |
        // | X6 |   | W0  W1* W2* W3* W3  W2  W1  |   | x6 |

        let twiddled1_mid = Self::fmadd(avx, twiddles0_re, sum1, rows[0]);
        let twiddled2_mid = Self::fmadd(avx, twiddles1_re, sum1, rows[0]);
        let twiddled3_mid = Self::fmadd(avx, twiddles2_re, sum1, rows[0]);
        let twiddled4_mid = Self::mul(avx, twiddles2_im, rotated6);
        let twiddled5_mid = Self::mul(avx, twiddles1_im, rotated6);
        let twiddled6_mid = Self::mul(avx, twiddles0_im, rotated6);

        let twiddled1_mid2 = Self::fmadd(avx, twiddles1_re, sum2, twiddled1_mid);
        let twiddled2_mid2 = Self::fmadd(avx, twiddles2_re, sum2, twiddled2_mid);
        let twiddled3_mid2 = Self::fmadd(avx, twiddles0_re, sum2, twiddled3_mid);
        let twiddled4_mid2 = Self::fnmadd(avx, twiddles0_im, rotated5, twiddled4_mid); // fnmadd instead of fmadd because we're actually re-using twiddle0 here. remember that this algorithm is all about factoring out conjugated multiplications -- this negation of the twiddle0 imaginaries is a reflection of one of those conugations
        let twiddled5_mid2 = Self::fnmadd(avx, twiddles2_im, rotated5, twiddled5_mid);
        let twiddled6_mid2 = Self::fmadd(avx, twiddles1_im, rotated5, twiddled6_mid);

        let twiddled1 = Self::fmadd(avx, twiddles2_re, sum3, twiddled1_mid2);
        let twiddled2 = Self::fmadd(avx, twiddles0_re, sum3, twiddled2_mid2);
        let twiddled3 = Self::fmadd(avx, twiddles1_re, sum3, twiddled3_mid2);
        let twiddled4 = Self::fmadd(avx, twiddles1_im, rotated4, twiddled4_mid2);
        let twiddled5 = Self::fnmadd(avx, twiddles0_im, rotated4, twiddled5_mid2);
        let twiddled6 = Self::fmadd(avx, twiddles2_im, rotated4, twiddled6_mid2);

        // Post-processing to mix the twiddle factors between the rest of the output
        let [output1, output6] = Self::column_butterfly2(avx, [twiddled1, twiddled6]);
        let [output2, output5] = Self::column_butterfly2(avx, [twiddled2, twiddled5]);
        let [output3, output4] = Self::column_butterfly2(avx, [twiddled3, twiddled4]);

        [
            output0, output1, output2, output3, output4, output5, output6,
        ]
    }

    #[inline(always)]
    fn column_butterfly8(avx: Avx, rows: [Self; 8], rotation: Rotation90<Self>) -> [Self; 8] {
        // Algorithm: 4x2 mixed radix

        // Size-4 FFTs down the columns
        let mid0 = Self::column_butterfly4(avx, [rows[0], rows[2], rows[4], rows[6]], rotation);
        let mut mid1 = Self::column_butterfly4(avx, [rows[1], rows[3], rows[5], rows[7]], rotation);

        // Apply twiddle factors
        mid1[1] = apply_butterfly8_twiddle1(avx, mid1[1], rotation);
        mid1[2] = mid1[2].rotate90(avx, rotation);
        mid1[3] = apply_butterfly8_twiddle3(avx, mid1[3], rotation);

        // Transpose the data and do size-2 FFTs down the columns
        let [output0, output1] = Self::column_butterfly2(avx, [mid0[0], mid1[0]]);
        let [output2, output3] = Self::column_butterfly2(avx, [mid0[1], mid1[1]]);
        let [output4, output5] = Self::column_butterfly2(avx, [mid0[2], mid1[2]]);
        let [output6, output7] = Self::column_butterfly2(avx, [mid0[3], mid1[3]]);

        [
            output0, output2, output4, output6, output1, output3, output5, output7,
        ]
    }

    #[inline(always)]
    fn column_butterfly11(avx: Avx, rows: [Self; 11], twiddles: [Self; 5]) -> [Self; 11] {
        // This algorithm is derived directly from the definition of the Dft of size 11
        // We'd theoretically have to do 100 complex multiplications for the Dft, but many of the twiddles we'd be multiplying by are conjugates of each other
        // By doing some algebra to expand the complex multiplications and factor out the real multiplications, we get this faster formula where we only do the equivalent of 9 multiplications

        // do some prep work before we can start applying twiddle factors
        let [sum1, diff10] = Self::column_butterfly2(avx, [rows[1], rows[10]]);
        let [sum2, diff9] = Self::column_butterfly2(avx, [rows[2], rows[9]]);
        let [sum3, diff8] = Self::column_butterfly2(avx, [rows[3], rows[8]]);
        let [sum4, diff7] = Self::column_butterfly2(avx, [rows[4], rows[7]]);
        let [sum5, diff6] = Self::column_butterfly2(avx, [rows[5], rows[6]]);

        let rotation = Self::make_rotation90(avx, FftDirection::Inverse);
        let rotated10 = Self::rotate90(diff10, avx, rotation);
        let rotated9 = Self::rotate90(diff9, avx, rotation);
        let rotated8 = Self::rotate90(diff8, avx, rotation);
        let rotated7 = Self::rotate90(diff7, avx, rotation);
        let rotated6 = Self::rotate90(diff6, avx, rotation);

        // to compute the first output, compute the sum of all elements. sum1, sum2, and sum3 already have the sum of 1+6 and 2+5 and 3+4 respectively, so if we add them, we'll get the sum of all 6
        let sum01 = Self::add(avx, rows[0], sum1);
        let sum23 = Self::add(avx, sum2, sum3);
        let sum45 = Self::add(avx, sum4, sum5);
        let sum0123 = Self::add(avx, sum01, sum23);
        let output0 = Self::add(avx, sum0123, sum45);

        // apply twiddle factors. This is probably pushing the limit of how much we should do with this technique.
        // We probably shouldn't do a size-11 FFT with this technique, for example, because this block of multiplies would grow quadratically
        let (twiddles0_re, twiddles0_im) = Self::duplicate_complex_components(twiddles[0], avx);
        let (twiddles1_re, twiddles1_im) = Self::duplicate_complex_components(twiddles[1], avx);
        let (twiddles2_re, twiddles2_im) = Self::duplicate_complex_components(twiddles[2], avx);
        let (twiddles3_re, twiddles3_im) = Self::duplicate_complex_components(twiddles[3], avx);
        let (twiddles4_re, twiddles4_im) = Self::duplicate_complex_components(twiddles[4], avx);

        let twiddled1 = Self::fmadd(avx, twiddles0_re, sum1, rows[0]);
        let twiddled2 = Self::fmadd(avx, twiddles1_re, sum1, rows[0]);
        let twiddled3 = Self::fmadd(avx, twiddles2_re, sum1, rows[0]);
        let twiddled4 = Self::fmadd(avx, twiddles3_re, sum1, rows[0]);
        let twiddled5 = Self::fmadd(avx, twiddles4_re, sum1, rows[0]);
        let twiddled6 = Self::mul(avx, twiddles4_im, rotated10);
        let twiddled7 = Self::mul(avx, twiddles3_im, rotated10);
        let twiddled8 = Self::mul(avx, twiddles2_im, rotated10);
        let twiddled9 = Self::mul(avx, twiddles1_im, rotated10);
        let twiddled10 = Self::mul(avx, twiddles0_im, rotated10);

        let twiddled1 = Self::fmadd(avx, twiddles1_re, sum2, twiddled1);
        let twiddled2 = Self::fmadd(avx, twiddles3_re, sum2, twiddled2);
        let twiddled3 = Self::fmadd(avx, twiddles4_re, sum2, twiddled3);
        let twiddled4 = Self::fmadd(avx, twiddles2_re, sum2, twiddled4);
        let twiddled5 = Self::fmadd(avx, twiddles0_re, sum2, twiddled5);
        let twiddled6 = Self::fnmadd(avx, twiddles0_im, rotated9, twiddled6);
        let twiddled7 = Self::fnmadd(avx, twiddles2_im, rotated9, twiddled7);
        let twiddled8 = Self::fnmadd(avx, twiddles4_im, rotated9, twiddled8);
        let twiddled9 = Self::fmadd(avx, twiddles3_im, rotated9, twiddled9);
        let twiddled10 = Self::fmadd(avx, twiddles1_im, rotated9, twiddled10);

        let twiddled1 = Self::fmadd(avx, twiddles2_re, sum3, twiddled1);
        let twiddled2 = Self::fmadd(avx, twiddles4_re, sum3, twiddled2);
        let twiddled3 = Self::fmadd(avx, twiddles1_re, sum3, twiddled3);
        let twiddled4 = Self::fmadd(avx, twiddles0_re, sum3, twiddled4);
        let twiddled5 = Self::fmadd(avx, twiddles3_re, sum3, twiddled5);
        let twiddled6 = Self::fmadd(avx, twiddles3_im, rotated8, twiddled6);
        let twiddled7 = Self::fmadd(avx, twiddles0_im, rotated8, twiddled7);
        let twiddled8 = Self::fnmadd(avx, twiddles1_im, rotated8, twiddled8);
        let twiddled9 = Self::fnmadd(avx, twiddles4_im, rotated8, twiddled9);
        let twiddled10 = Self::fmadd(avx, twiddles2_im, rotated8, twiddled10);

        let twiddled1 = Self::fmadd(avx, twiddles3_re, sum4, twiddled1);
        let twiddled2 = Self::fmadd(avx, twiddles2_re, sum4, twiddled2);
        let twiddled3 = Self::fmadd(avx, twiddles0_re, sum4, twiddled3);
        let twiddled4 = Self::fmadd(avx, twiddles4_re, sum4, twiddled4);
        let twiddled5 = Self::fmadd(avx, twiddles1_re, sum4, twiddled5);
        let twiddled6 = Self::fnmadd(avx, twiddles1_im, rotated7, twiddled6);
        let twiddled7 = Self::fmadd(avx, twiddles4_im, rotated7, twiddled7);
        let twiddled8 = Self::fmadd(avx, twiddles0_im, rotated7, twiddled8);
        let twiddled9 = Self::fnmadd(avx, twiddles2_im, rotated7, twiddled9);
        let twiddled10 = Self::fmadd(avx, twiddles3_im, rotated7, twiddled10);

        let twiddled1 = Self::fmadd(avx, twiddles4_re, sum5, twiddled1);
        let twiddled2 = Self::fmadd(avx, twiddles0_re, sum5, twiddled2);
        let twiddled3 = Self::fmadd(avx, twiddles3_re, sum5, twiddled3);
        let twiddled4 = Self::fmadd(avx, twiddles1_re, sum5, twiddled4);
        let twiddled5 = Self::fmadd(avx, twiddles2_re, sum5, twiddled5);
        let twiddled6 = Self::fmadd(avx, twiddles2_im, rotated6, twiddled6);
        let twiddled7 = Self::fnmadd(avx, twiddles1_im, rotated6, twiddled7);
        let twiddled8 = Self::fmadd(avx, twiddles3_im, rotated6, twiddled8);
        let twiddled9 = Self::fnmadd(avx, twiddles0_im, rotated6, twiddled9);
        let twiddled10 = Self::fmadd(avx, twiddles4_im, rotated6, twiddled10);

        // Post-processing to mix the twiddle factors between the rest of the output
        let [output1, output10] = Self::column_butterfly2(avx, [twiddled1, twiddled10]);
        let [output2, output9] = Self::column_butterfly2(avx, [twiddled2, twiddled9]);
        let [output3, output8] = Self::column_butterfly2(avx, [twiddled3, twiddled8]);
        let [output4, output7] = Self::column_butterfly2(avx, [twiddled4, twiddled7]);
        let [output5, output6] = Self::column_butterfly2(avx, [twiddled5, twiddled6]);

        [
            output0, output1, output2, output3, output4, output5, output6, output7, output8,
            output9, output10,
        ]
    }
}

/// A 256-bit SIMD vector of complex numbers, stored with the real values and imaginary values interleaved.
/// Implemented for __m256, __m256d
///
/// This trait implements things specific to 256-types, like splitting a 256 vector into 128 vectors
/// For compiler-placation reasons, all interactions/awareness the scalar type go here
pub trait AvxVector256: AvxVector {
    type HalfVector: AvxVector128<FullVector = Self>;
    type ScalarType: AvxNum<VectorType = Self>;

    fn lo(self, avx: Avx) -> Self::HalfVector;
    fn hi(self, avx: Avx) -> Self::HalfVector;
    fn merge(avx: Avx, lo: Self::HalfVector, hi: Self::HalfVector) -> Self;

    /// Fill a vector by repeating the provided complex number as many times as possible
    fn broadcast_complex_elements(avx: Avx, value: Complex<Self::ScalarType>) -> Self;

    // loads/stores of complex numbers
    fn load_complex(avx: Avx, input: &[Complex<Self::ScalarType>]) -> Self;
    fn store_complex(avx: Avx, output: &mut [Complex<Self::ScalarType>], data: Self);

    // Rader counts complex pairs. Keep f32 pairs at their native alignment,
    // including when the first pair starts at 4 mod 8.
    fn gather_complex(avx: Avx, input: &[Complex<Self::ScalarType>], indexes: [usize; 4]) -> Self;

    // Partial loads and stores require only the stated number of readable or
    // writable complex elements, with their native scalar alignment. Do not
    // access another element. Unused lanes must be zero after a load.
    // unimplemented!() if Self::COMPLEX_PER_VECTOR is not greater than the partial count
    fn load_partial1_complex(avx: Avx, input: &[Complex<Self::ScalarType>]) -> Self::HalfVector;
    fn load_partial2_complex(avx: Avx, input: &[Complex<Self::ScalarType>]) -> Self::HalfVector;
    fn load_partial3_complex(avx: Avx, input: &[Complex<Self::ScalarType>]) -> Self;
    fn store_partial1_complex(
        avx: Avx,
        output: &mut [Complex<Self::ScalarType>],
        data: Self::HalfVector,
    );
    fn store_partial2_complex(
        avx: Avx,
        output: &mut [Complex<Self::ScalarType>],
        data: Self::HalfVector,
    );
    fn store_partial3_complex(avx: Avx, output: &mut [Complex<Self::ScalarType>], data: Self);

    #[inline(always)]
    fn column_butterfly6(avx: Avx, rows: [Self; 6], twiddles: Self) -> [Self; 6] {
        // Algorithm: 3x2 good-thomas

        // Size-3 FFTs down the columns of our reordered array
        let mid0 = Self::column_butterfly3(avx, [rows[0], rows[2], rows[4]], twiddles);
        let mid1 = Self::column_butterfly3(avx, [rows[3], rows[5], rows[1]], twiddles);

        // We normally would put twiddle factors right here, but since this is good-thomas algorithm, we don't need twiddle factors

        // Transpose the data and do size-2 FFTs down the columns
        let [output0, output1] = Self::column_butterfly2(avx, [mid0[0], mid1[0]]);
        let [output2, output3] = Self::column_butterfly2(avx, [mid0[1], mid1[1]]);
        let [output4, output5] = Self::column_butterfly2(avx, [mid0[2], mid1[2]]);

        // Reorder into output
        [output0, output3, output4, output1, output2, output5]
    }

    #[inline(always)]
    fn column_butterfly9(
        avx: Avx,
        rows: [Self; 9],
        twiddles: [Self; 3],
        butterfly3_twiddles: Self,
    ) -> [Self; 9] {
        // Algorithm: 3x3 mixed radix

        // Size-3 FFTs down the columns
        let mid0 = Self::column_butterfly3(avx, [rows[0], rows[3], rows[6]], butterfly3_twiddles);
        let mut mid1 =
            Self::column_butterfly3(avx, [rows[1], rows[4], rows[7]], butterfly3_twiddles);
        let mut mid2 =
            Self::column_butterfly3(avx, [rows[2], rows[5], rows[8]], butterfly3_twiddles);

        // Apply twiddle factors. Note that we're re-using twiddles[1]
        mid1[1] = Self::mul_complex(avx, twiddles[0], mid1[1]);
        mid1[2] = Self::mul_complex(avx, twiddles[1], mid1[2]);
        mid2[1] = Self::mul_complex(avx, twiddles[1], mid2[1]);
        mid2[2] = Self::mul_complex(avx, twiddles[2], mid2[2]);

        let [output0, output1, output2] =
            Self::column_butterfly3(avx, [mid0[0], mid1[0], mid2[0]], butterfly3_twiddles);
        let [output3, output4, output5] =
            Self::column_butterfly3(avx, [mid0[1], mid1[1], mid2[1]], butterfly3_twiddles);
        let [output6, output7, output8] =
            Self::column_butterfly3(avx, [mid0[2], mid1[2], mid2[2]], butterfly3_twiddles);

        [
            output0, output3, output6, output1, output4, output7, output2, output5, output8,
        ]
    }

    #[inline(always)]
    fn column_butterfly12(
        avx: Avx,
        rows: [Self; 12],
        butterfly3_twiddles: Self,
        rotation: Rotation90<Self>,
    ) -> [Self; 12] {
        // Algorithm: 4x3 good-thomas

        // Size-4 FFTs down the columns of our reordered array
        let mid0 = Self::column_butterfly4(avx, [rows[0], rows[3], rows[6], rows[9]], rotation);
        let mid1 = Self::column_butterfly4(avx, [rows[4], rows[7], rows[10], rows[1]], rotation);
        let mid2 = Self::column_butterfly4(avx, [rows[8], rows[11], rows[2], rows[5]], rotation);

        // Since this is good-thomas algorithm, we don't need twiddle factors

        // Transpose the data and do size-2 FFTs down the columns
        let [output0, output1, output2] =
            Self::column_butterfly3(avx, [mid0[0], mid1[0], mid2[0]], butterfly3_twiddles);
        let [output3, output4, output5] =
            Self::column_butterfly3(avx, [mid0[1], mid1[1], mid2[1]], butterfly3_twiddles);
        let [output6, output7, output8] =
            Self::column_butterfly3(avx, [mid0[2], mid1[2], mid2[2]], butterfly3_twiddles);
        let [output9, output10, output11] =
            Self::column_butterfly3(avx, [mid0[3], mid1[3], mid2[3]], butterfly3_twiddles);

        [
            output0, output4, output8, output9, output1, output5, output6, output10, output2,
            output3, output7, output11,
        ]
    }
}

/// A 128-bit SIMD vector of complex numbers, stored with the real values and imaginary values interleaved.
/// Implemented for __m128, __m128d, but these are all oriented around AVX, so don't call methods on these from a SSE-only context
///
/// This trait implements things specific to 128-types, like merging 2 128 vectors into a 256 vector
pub trait AvxVector128: AvxVector {
    type FullVector: AvxVector256<HalfVector = Self>;

    fn merge(avx: Avx, lo: Self, hi: Self) -> Self::FullVector;
    fn zero_extend(self, avx: Avx) -> Self::FullVector;

    fn lo(avx: Avx, input: Self::FullVector) -> Self;
    fn hi(avx: Avx, input: Self::FullVector) -> Self;
    fn split(avx: Avx, input: Self::FullVector) -> (Self, Self) {
        (Self::lo(avx, input), Self::hi(avx, input))
    }
    fn lo_rotation(avx: Avx, input: Rotation90<Self::FullVector>) -> Rotation90<Self>;

    /// Fill a vector by repeating the provided complex number as many times as possible
    fn broadcast_complex_elements(
        avx: Avx,
        value: Complex<<<Self as AvxVector128>::FullVector as AvxVector256>::ScalarType>,
    ) -> Self;

    fn gather_partial_complex(
        avx: Avx,
        input: &[Complex<<Self::FullVector as AvxVector256>::ScalarType>],
        indexes: [usize; 2],
    ) -> Self;

    #[inline(always)]
    fn column_butterfly6(avx: Avx, rows: [Self; 6], twiddles: Self::FullVector) -> [Self; 6] {
        // Algorithm: 3x2 good-thomas

        // if we merge some of our 128 registers into 256 registers, we can do 1 inner butterfly3 instead of 2
        let rows03 = Self::merge(avx, rows[0], rows[3]);
        let rows25 = Self::merge(avx, rows[2], rows[5]);
        let rows41 = Self::merge(avx, rows[4], rows[1]);

        // Size-3 FFTs down the columns of our reordered array
        let mid = Self::FullVector::column_butterfly3(avx, [rows03, rows25, rows41], twiddles);

        // We normally would put twiddle factors right here, but since this is good-thomas algorithm, we don't need twiddle factors

        // we can't use our merged columns anymore. so split them back into half vectors
        let (mid0_0, mid1_0) = Self::split(avx, mid[0]);
        let (mid0_1, mid1_1) = Self::split(avx, mid[1]);
        let (mid0_2, mid1_2) = Self::split(avx, mid[2]);

        // Transpose the data and do size-2 FFTs down the columns
        let [output0, output1] = Self::column_butterfly2(avx, [mid0_0, mid1_0]);
        let [output2, output3] = Self::column_butterfly2(avx, [mid0_1, mid1_1]);
        let [output4, output5] = Self::column_butterfly2(avx, [mid0_2, mid1_2]);

        // Reorder into output
        [output0, output3, output4, output1, output2, output5]
    }

    #[inline(always)]
    fn column_butterfly9(
        avx: Avx,
        rows: [Self; 9],
        twiddles_merged: [Self::FullVector; 2],
        butterfly3_twiddles: Self::FullVector,
    ) -> [Self; 9] {
        // Algorithm: 3x3 mixed radix

        // if we merge some of our 128 registers into 256 registers, we can do 2 inner butterfly3's instead of 3
        let rows12 = Self::merge(avx, rows[1], rows[2]);
        let rows45 = Self::merge(avx, rows[4], rows[5]);
        let rows78 = Self::merge(avx, rows[7], rows[8]);

        let mid0 = Self::column_butterfly3(
            avx,
            [rows[0], rows[3], rows[6]],
            Self::lo(avx, butterfly3_twiddles),
        );
        let mut mid12 =
            Self::FullVector::column_butterfly3(avx, [rows12, rows45, rows78], butterfly3_twiddles);

        // Apply twiddle factors. we're applying them on the merged set of vectors, so we need slightly different twiddle factors
        mid12[1] = Self::FullVector::mul_complex(avx, twiddles_merged[0], mid12[1]);
        mid12[2] = Self::FullVector::mul_complex(avx, twiddles_merged[1], mid12[2]);

        // we can't use our merged columns anymore. so split them back into half vectors
        let (mid1_0, mid2_0) = Self::split(avx, mid12[0]);
        let (mid1_1, mid2_1) = Self::split(avx, mid12[1]);
        let (mid1_2, mid2_2) = Self::split(avx, mid12[2]);

        // Re-merge our half vectors into different, transposed full vectors. Thankfully the compiler is smart enough to combine these inserts and extracts into permutes
        let transposed12 = Self::merge(avx, mid0[1], mid0[2]);
        let transposed45 = Self::merge(avx, mid1_1, mid1_2);
        let transposed78 = Self::merge(avx, mid2_1, mid2_2);

        let [output0, output1, output2] = Self::column_butterfly3(
            avx,
            [mid0[0], mid1_0, mid2_0],
            Self::lo(avx, butterfly3_twiddles),
        );
        let [output36, output47, output58] = Self::FullVector::column_butterfly3(
            avx,
            [transposed12, transposed45, transposed78],
            butterfly3_twiddles,
        );

        // Finally, extract our second set of merged columns
        let (output3, output6) = Self::split(avx, output36);
        let (output4, output7) = Self::split(avx, output47);
        let (output5, output8) = Self::split(avx, output58);

        [
            output0, output3, output6, output1, output4, output7, output2, output5, output8,
        ]
    }

    #[inline(always)]
    fn column_butterfly12(
        avx: Avx,
        rows: [Self; 12],
        butterfly3_twiddles: Self::FullVector,
        rotation: Rotation90<Self::FullVector>,
    ) -> [Self; 12] {
        // Algorithm: 4x3 good-thomas

        // if we merge some of our 128 registers into 256 registers, we can do 2 inner butterfly4's instead of 3
        let rows48 = Self::merge(avx, rows[4], rows[8]);
        let rows711 = Self::merge(avx, rows[7], rows[11]);
        let rows102 = Self::merge(avx, rows[10], rows[2]);
        let rows15 = Self::merge(avx, rows[1], rows[5]);

        // Size-4 FFTs down the columns of our reordered array
        let mid0 = Self::column_butterfly4(
            avx,
            [rows[0], rows[3], rows[6], rows[9]],
            Self::lo_rotation(avx, rotation),
        );
        let mid12 =
            Self::FullVector::column_butterfly4(avx, [rows48, rows711, rows102, rows15], rotation);

        // We normally would put twiddle factors right here, but since this is good-thomas algorithm, we don't need twiddle factors

        // we can't use our merged columns anymore. so split them back into half vectors
        let (mid1_0, mid2_0) = Self::split(avx, mid12[0]);
        let (mid1_1, mid2_1) = Self::split(avx, mid12[1]);
        let (mid1_2, mid2_2) = Self::split(avx, mid12[2]);
        let (mid1_3, mid2_3) = Self::split(avx, mid12[3]);

        // Re-merge our half vectors into different, transposed full vectors. This will let us do 2 inner butterfly 3's instead of 4!
        // Thankfully the compiler is smart enough to combine these inserts and extracts into permutes
        let transposed03 = Self::merge(avx, mid0[0], mid0[1]);
        let transposed14 = Self::merge(avx, mid1_0, mid1_1);
        let transposed25 = Self::merge(avx, mid2_0, mid2_1);

        let transposed69 = Self::merge(avx, mid0[2], mid0[3]);
        let transposed710 = Self::merge(avx, mid1_2, mid1_3);
        let transposed811 = Self::merge(avx, mid2_2, mid2_3);

        // Transpose the data and do size-2 FFTs down the columns
        let [output03, output14, output25] = Self::FullVector::column_butterfly3(
            avx,
            [transposed03, transposed14, transposed25],
            butterfly3_twiddles,
        );
        let [output69, output710, output811] = Self::FullVector::column_butterfly3(
            avx,
            [transposed69, transposed710, transposed811],
            butterfly3_twiddles,
        );

        // Finally, extract our second set of merged columns
        let (output0, output3) = Self::split(avx, output03);
        let (output1, output4) = Self::split(avx, output14);
        let (output2, output5) = Self::split(avx, output25);
        let (output6, output9) = Self::split(avx, output69);
        let (output7, output10) = Self::split(avx, output710);
        let (output8, output11) = Self::split(avx, output811);

        [
            output0, output4, output8, output9, output1, output5, output6, output10, output2,
            output3, output7, output11,
        ]
    }
}

#[inline(always)]
pub fn apply_butterfly8_twiddle1<V: AvxVector>(avx: Avx, input: V, rotation: Rotation90<V>) -> V {
    let rotated = input.rotate90(avx, rotation);
    let combined = V::add(avx, rotated, input);
    V::mul(avx, V::half_root2(avx), combined)
}
#[inline(always)]
pub fn apply_butterfly8_twiddle3<V: AvxVector>(avx: Avx, input: V, rotation: Rotation90<V>) -> V {
    let rotated = input.rotate90(avx, rotation);
    let combined = V::sub(avx, rotated, input);
    V::mul(avx, V::half_root2(avx), combined)
}

#[repr(transparent)]
#[derive(Clone, Copy, Debug)]
pub struct Rotation90<V>(V);
impl<V: AvxVector256> Rotation90<V> {
    #[inline(always)]
    pub fn lo(self, avx: Avx) -> Rotation90<V::HalfVector> {
        Rotation90(self.0.lo(avx))
    }
}

// Define vector arithmetic inside a safe, feature-gated function so
// the compiler checks every intrinsic and any future change to its body.
macro_rules! avx_op {
    (fn $name:ident($proof:ident: Avx $(, $arg:ident: $ty:ty)* $(,)?) -> $ret:ty $body:block) => {
        #[inline(always)]
        fn $name($proof: Avx, $($arg: $ty),*) -> $ret {
            #[inline(always)]
            #[target_feature(enable = "avx,fma")]
            #[forbid(unsafe_code)]
            fn apply($proof: Avx, $($arg: $ty),*) -> $ret $body
            // SAFETY: Constructing Avx requires AVX and FMA.
            unsafe { apply($proof, $($arg),*) }
        }
    };
    (fn $name:ident($value:ident: $vector:ty, $proof:ident: Avx) -> $ret:ty $body:block) => {
        #[inline(always)]
        fn $name(self, $proof: Avx) -> $ret {
            #[inline(always)]
            #[target_feature(enable = "avx,fma")]
            #[forbid(unsafe_code)]
            fn apply($value: $vector, $proof: Avx) -> $ret $body
            // SAFETY: Constructing Avx requires AVX and FMA.
            unsafe { apply(self, $proof) }
        }
    };
}

impl AvxVector for __m256 {
    const COMPLEX_PER_VECTOR: usize = 4;

    avx_op! {
        fn zero(_avx: Avx) -> __m256 {
            _mm256_setzero_ps()
        }
    }
    avx_op! {
        fn half_root2(_avx: Avx) -> __m256 {
            // note: we're computing a square root here, but checking the assembly says the compiler is smart enough to turn this into a constant
            _mm256_broadcast_ss(&core::f32::consts::FRAC_1_SQRT_2)
        }
    }

    avx_op! {
        fn xor(_avx: Avx, left: __m256, right: __m256) -> __m256 {
            _mm256_xor_ps(left, right)
        }
    }
    avx_op! {
        fn neg(value: __m256, _avx: Avx) -> __m256 {
            _mm256_xor_ps(value, _mm256_broadcast_ss(&-0.0))
        }
    }
    avx_op! {
        fn add(_avx: Avx, left: __m256, right: __m256) -> __m256 {
            _mm256_add_ps(left, right)
        }
    }
    avx_op! {
        fn sub(_avx: Avx, left: __m256, right: __m256) -> __m256 {
            _mm256_sub_ps(left, right)
        }
    }
    avx_op! {
        fn mul(_avx: Avx, left: __m256, right: __m256) -> __m256 {
            _mm256_mul_ps(left, right)
        }
    }
    avx_op! {
        fn fmadd(_avx: Avx, left: __m256, right: __m256, add: __m256) -> __m256 {
            _mm256_fmadd_ps(left, right, add)
        }
    }
    avx_op! {
        fn fnmadd(_avx: Avx, left: __m256, right: __m256, add: __m256) -> __m256 {
            _mm256_fnmadd_ps(left, right, add)
        }
    }
    avx_op! {
        fn fmaddsub(_avx: Avx, left: __m256, right: __m256, add: __m256) -> __m256 {
            _mm256_fmaddsub_ps(left, right, add)
        }
    }
    avx_op! {
        fn fmsubadd(_avx: Avx, left: __m256, right: __m256, add: __m256) -> __m256 {
            _mm256_fmsubadd_ps(left, right, add)
        }
    }
    avx_op! {
        fn reverse_complex_elements(value: __m256, _avx: Avx) -> __m256 {
            // swap the elements in-lane
            let permuted = _mm256_permute_ps(value, 0x4E);
            // swap the lanes
            _mm256_permute2f128_ps(permuted, permuted, 0x01)
        }
    }
    avx_op! {
        fn unpacklo_complex(_avx: Avx, rows: [__m256; 2]) -> __m256 {
            let row0_double = _mm256_castps_pd(rows[0]);
            let row1_double = _mm256_castps_pd(rows[1]);
            let unpacked = _mm256_unpacklo_pd(row0_double, row1_double);
            _mm256_castpd_ps(unpacked)
        }
    }
    avx_op! {
        fn unpackhi_complex(_avx: Avx, rows: [__m256; 2]) -> __m256 {
            let row0_double = _mm256_castps_pd(rows[0]);
            let row1_double = _mm256_castps_pd(rows[1]);
            let unpacked = _mm256_unpackhi_pd(row0_double, row1_double);
            _mm256_castpd_ps(unpacked)
        }
    }

    avx_op! {
        fn swap_complex_components(value: __m256, _avx: Avx) -> __m256 {
            _mm256_permute_ps(value, 0xB1)
        }
    }

    avx_op! {
        fn duplicate_complex_components(value: __m256, _avx: Avx) -> (__m256, __m256) {
            (_mm256_moveldup_ps(value), _mm256_movehdup_ps(value))
        }
    }

    #[inline(always)]
    fn make_rotation90(avx: Avx, direction: FftDirection) -> Rotation90<Self> {
        let broadcast = match direction {
            FftDirection::Forward => Complex::new(-0.0, 0.0),
            FftDirection::Inverse => Complex::new(0.0, -0.0),
        };
        Rotation90(Self::broadcast_complex_elements(avx, broadcast))
    }

    #[inline(always)]
    fn make_mixedradix_twiddle_chunk(
        avx: Avx,
        x: usize,
        y: usize,
        len: usize,
        direction: FftDirection,
    ) -> Self {
        let twiddle_chunk =
            mixedradix_twiddles::<f32, { Self::COMPLEX_PER_VECTOR }>(x, y, len, direction);

        twiddle_chunk.as_slice().load_complex(avx, 0)
    }

    #[inline(always)]
    fn broadcast_twiddle(avx: Avx, index: usize, len: usize, direction: FftDirection) -> Self {
        Self::broadcast_complex_elements(avx, twiddles::compute_twiddle(index, len, direction))
    }

    avx_op! {
        fn transpose2_packed(avx: Avx, rows: [__m256; 2]) -> [__m256; 2] {
            let unpacked = __m256::unpack_complex(avx, rows);
            let output0 = _mm256_permute2f128_ps(unpacked[0], unpacked[1], 0x20);
            let output1 = _mm256_permute2f128_ps(unpacked[0], unpacked[1], 0x31);

            [output0, output1]
        }
    }
    avx_op! {
        fn transpose3_packed(avx: Avx, rows: [__m256; 3]) -> [__m256; 3] {
            let unpacked0 = __m256::unpacklo_complex(avx, [rows[0], rows[1]]);
            let unpacked2 = __m256::unpackhi_complex(avx, [rows[1], rows[2]]);

            // output0 and output2 each need to swap some elements. thankfully we can blend those elements into the same intermediate value, and then do a permute 128 from there
            let blended = _mm256_blend_ps(rows[0], rows[2], 0x33);

            let output1 = _mm256_permute2f128_ps(unpacked0, unpacked2, 0x12);

            let output0 = _mm256_permute2f128_ps(unpacked0, blended, 0x20);
            let output2 = _mm256_permute2f128_ps(unpacked2, blended, 0x13);

            [output0, output1, output2]
        }
    }
    avx_op! {
        fn transpose4_packed(avx: Avx, rows: [__m256; 4]) -> [__m256; 4] {
            let permute0 = _mm256_permute2f128_ps(rows[0], rows[2], 0x20);
            let permute1 = _mm256_permute2f128_ps(rows[1], rows[3], 0x20);
            let permute2 = _mm256_permute2f128_ps(rows[0], rows[2], 0x31);
            let permute3 = _mm256_permute2f128_ps(rows[1], rows[3], 0x31);

            let [unpacked0, unpacked1] = __m256::unpack_complex(avx, [permute0, permute1]);
            let [unpacked2, unpacked3] = __m256::unpack_complex(avx, [permute2, permute3]);

            [unpacked0, unpacked1, unpacked2, unpacked3]
        }
    }
    avx_op! {
        fn transpose5_packed(avx: Avx, rows: [__m256; 5]) -> [__m256; 5] {
            let unpacked0 = __m256::unpacklo_complex(avx, [rows[0], rows[1]]);
            let unpacked1 = __m256::unpackhi_complex(avx, [rows[1], rows[2]]);
            let unpacked2 = __m256::unpacklo_complex(avx, [rows[2], rows[3]]);
            let unpacked3 = __m256::unpackhi_complex(avx, [rows[3], rows[4]]);
            let blended04 = _mm256_blend_ps(rows[0], rows[4], 0x33);

            [
                _mm256_permute2f128_ps(unpacked0, unpacked2, 0x20),
                _mm256_permute2f128_ps(blended04, unpacked1, 0x20),
                _mm256_blend_ps(unpacked0, unpacked3, 0x0f),
                _mm256_permute2f128_ps(unpacked2, blended04, 0x31),
                _mm256_permute2f128_ps(unpacked1, unpacked3, 0x31),
            ]
        }
    }
    avx_op! {
        fn transpose6_packed(avx: Avx, rows: [__m256; 6]) -> [__m256; 6] {
            let [unpacked0, unpacked1] = __m256::unpack_complex(avx, [rows[0], rows[1]]);
            let [unpacked2, unpacked3] = __m256::unpack_complex(avx, [rows[2], rows[3]]);
            let [unpacked4, unpacked5] = __m256::unpack_complex(avx, [rows[4], rows[5]]);

            [
                _mm256_permute2f128_ps(unpacked0, unpacked2, 0x20),
                _mm256_permute2f128_ps(unpacked1, unpacked4, 0x02),
                _mm256_permute2f128_ps(unpacked3, unpacked5, 0x20),
                _mm256_permute2f128_ps(unpacked0, unpacked2, 0x31),
                _mm256_permute2f128_ps(unpacked1, unpacked4, 0x13),
                _mm256_permute2f128_ps(unpacked3, unpacked5, 0x31),
            ]
        }
    }
    avx_op! {
        fn transpose7_packed(avx: Avx, rows: [__m256; 7]) -> [__m256; 7] {
            let unpacked0 = __m256::unpacklo_complex(avx, [rows[0], rows[1]]);
            let unpacked1 = __m256::unpackhi_complex(avx, [rows[1], rows[2]]);
            let unpacked2 = __m256::unpacklo_complex(avx, [rows[2], rows[3]]);
            let unpacked3 = __m256::unpackhi_complex(avx, [rows[3], rows[4]]);
            let unpacked4 = __m256::unpacklo_complex(avx, [rows[4], rows[5]]);
            let unpacked5 = __m256::unpackhi_complex(avx, [rows[5], rows[6]]);
            let blended06 = _mm256_blend_ps(rows[0], rows[6], 0x33);

            [
                _mm256_permute2f128_ps(unpacked0, unpacked2, 0x20),
                _mm256_permute2f128_ps(unpacked4, blended06, 0x20),
                _mm256_permute2f128_ps(unpacked1, unpacked3, 0x20),
                _mm256_blend_ps(unpacked0, unpacked5, 0x0f),
                _mm256_permute2f128_ps(unpacked2, unpacked4, 0x31),
                _mm256_permute2f128_ps(blended06, unpacked1, 0x31),
                _mm256_permute2f128_ps(unpacked3, unpacked5, 0x31),
            ]
        }
    }
    #[inline(always)]
    fn transpose8_packed(avx: Avx, rows: [Self; 8]) -> [Self; 8] {
        let chunk0 = [rows[0], rows[1], rows[2], rows[3]];
        let chunk1 = [rows[4], rows[5], rows[6], rows[7]];

        let output0 = Self::transpose4_packed(avx, chunk0);
        let output1 = Self::transpose4_packed(avx, chunk1);

        [
            output0[0], output1[0], output0[1], output1[1], output0[2], output1[2], output0[3],
            output1[3],
        ]
    }
    avx_op! {
        fn transpose9_packed(avx: Avx, rows: [__m256; 9]) -> [__m256; 9] {
            let unpacked0 = __m256::unpacklo_complex(avx, [rows[0], rows[1]]);
            let unpacked1 = __m256::unpackhi_complex(avx, [rows[1], rows[2]]);
            let unpacked2 = __m256::unpacklo_complex(avx, [rows[2], rows[3]]);
            let unpacked3 = __m256::unpackhi_complex(avx, [rows[3], rows[4]]);
            let unpacked5 = __m256::unpacklo_complex(avx, [rows[4], rows[5]]);
            let unpacked6 = __m256::unpackhi_complex(avx, [rows[5], rows[6]]);
            let unpacked7 = __m256::unpacklo_complex(avx, [rows[6], rows[7]]);
            let unpacked8 = __m256::unpackhi_complex(avx, [rows[7], rows[8]]);
            let blended9 = _mm256_blend_ps(rows[0], rows[8], 0x33);

            [
                _mm256_permute2f128_ps(unpacked0, unpacked2, 0x20),
                _mm256_permute2f128_ps(unpacked5, unpacked7, 0x20),
                _mm256_permute2f128_ps(blended9, unpacked1, 0x20),
                _mm256_permute2f128_ps(unpacked3, unpacked6, 0x20),
                _mm256_blend_ps(unpacked0, unpacked8, 0x0f),
                _mm256_permute2f128_ps(unpacked2, unpacked5, 0x31),
                _mm256_permute2f128_ps(unpacked7, blended9, 0x31),
                _mm256_permute2f128_ps(unpacked1, unpacked3, 0x31),
                _mm256_permute2f128_ps(unpacked6, unpacked8, 0x31),
            ]
        }
    }
    avx_op! {
        fn transpose11_packed(avx: Avx, rows: [__m256; 11]) -> [__m256; 11] {
            let unpacked0 = __m256::unpacklo_complex(avx, [rows[0], rows[1]]);
            let unpacked1 = __m256::unpackhi_complex(avx, [rows[1], rows[2]]);
            let unpacked2 = __m256::unpacklo_complex(avx, [rows[2], rows[3]]);
            let unpacked3 = __m256::unpackhi_complex(avx, [rows[3], rows[4]]);
            let unpacked4 = __m256::unpacklo_complex(avx, [rows[4], rows[5]]);
            let unpacked5 = __m256::unpackhi_complex(avx, [rows[5], rows[6]]);
            let unpacked6 = __m256::unpacklo_complex(avx, [rows[6], rows[7]]);
            let unpacked7 = __m256::unpackhi_complex(avx, [rows[7], rows[8]]);
            let unpacked8 = __m256::unpacklo_complex(avx, [rows[8], rows[9]]);
            let unpacked9 = __m256::unpackhi_complex(avx, [rows[9], rows[10]]);
            let blended10 = _mm256_blend_ps(rows[0], rows[10], 0x33);

            [
                _mm256_permute2f128_ps(unpacked0, unpacked2, 0x20),
                _mm256_permute2f128_ps(unpacked4, unpacked6, 0x20),
                _mm256_permute2f128_ps(unpacked8, blended10, 0x20),
                _mm256_permute2f128_ps(unpacked1, unpacked3, 0x20),
                _mm256_permute2f128_ps(unpacked5, unpacked7, 0x20),
                _mm256_blend_ps(unpacked0, unpacked9, 0x0f),
                _mm256_permute2f128_ps(unpacked2, unpacked4, 0x31),
                _mm256_permute2f128_ps(unpacked6, unpacked8, 0x31),
                _mm256_permute2f128_ps(blended10, unpacked1, 0x31),
                _mm256_permute2f128_ps(unpacked3, unpacked5, 0x31),
                _mm256_permute2f128_ps(unpacked7, unpacked9, 0x31),
            ]
        }
    }
    #[inline(always)]
    fn transpose12_packed(avx: Avx, rows: [Self; 12]) -> [Self; 12] {
        let chunk0 = [rows[0], rows[1], rows[2], rows[3]];
        let chunk1 = [rows[4], rows[5], rows[6], rows[7]];
        let chunk2 = [rows[8], rows[9], rows[10], rows[11]];

        let output0 = Self::transpose4_packed(avx, chunk0);
        let output1 = Self::transpose4_packed(avx, chunk1);
        let output2 = Self::transpose4_packed(avx, chunk2);

        [
            output0[0], output1[0], output2[0], output0[1], output1[1], output2[1], output0[2],
            output1[2], output2[2], output0[3], output1[3], output2[3],
        ]
    }
    #[inline(always)]
    fn transpose16_packed(avx: Avx, rows: [Self; 16]) -> [Self; 16] {
        let chunk0 = [
            rows[0], rows[1], rows[2], rows[3], rows[4], rows[5], rows[6], rows[7],
        ];
        let chunk1 = [
            rows[8], rows[9], rows[10], rows[11], rows[12], rows[13], rows[14], rows[15],
        ];

        let output0 = Self::transpose8_packed(avx, chunk0);
        let output1 = Self::transpose8_packed(avx, chunk1);

        [
            output0[0], output0[1], output1[0], output1[1], output0[2], output0[3], output1[2],
            output1[3], output0[4], output0[5], output1[4], output1[5], output0[6], output0[7],
            output1[6], output1[7],
        ]
    }
}

impl AvxVector256 for __m256 {
    type ScalarType = f32;
    type HalfVector = __m128;

    avx_op! {
        fn lo(value: __m256, _avx: Avx) -> __m128 {
            _mm256_castps256_ps128(value)
        }
    }
    avx_op! {
        fn hi(value: __m256, _avx: Avx) -> __m128 {
            _mm256_extractf128_ps(value, 1)
        }
    }
    avx_op! {
        fn merge(_avx: Avx, lo: __m128, hi: __m128) -> __m256 {
            _mm256_insertf128_ps(_mm256_castps128_ps256(lo), hi, 1)
        }
    }

    avx_op! {
        fn broadcast_complex_elements(_avx: Avx, value: Complex<f32>) -> __m256 {
            _mm256_set_ps(
                value.im, value.re, value.im, value.re, value.im, value.re, value.im, value.re,
            )
        }
    }

    #[inline(always)]
    fn load_complex(_avx: Avx, input: &[Complex<Self::ScalarType>]) -> Self {
        bytemuck::must_cast(*input.first_chunk::<4>().expect("vector input"))
    }
    #[inline(always)]
    fn store_complex(_avx: Avx, output: &mut [Complex<Self::ScalarType>], data: Self) {
        *output.first_chunk_mut::<4>().expect("vector output") = bytemuck::must_cast(data);
    }
    #[inline(always)]
    fn gather_complex(_avx: Avx, input: &[Complex<f32>], indexes: [usize; 4]) -> Self {
        bytemuck::must_cast(indexes.map(|i| input[i]))
    }

    #[inline(always)]
    fn load_partial1_complex(_avx: Avx, input: &[Complex<Self::ScalarType>]) -> Self::HalfVector {
        bytemuck::must_cast([input[0], Complex::new(0.0f32, 0.0)])
    }
    #[inline(always)]
    fn load_partial2_complex(_avx: Avx, input: &[Complex<Self::ScalarType>]) -> Self::HalfVector {
        bytemuck::must_cast(*input.first_chunk::<2>().expect("vector input"))
    }
    #[inline(always)]
    fn load_partial3_complex(avx: Avx, input: &[Complex<Self::ScalarType>]) -> Self {
        let lo = Self::load_partial2_complex(avx, input);
        let hi = Self::load_partial1_complex(avx, &input[2..]);
        Self::merge(avx, lo, hi)
    }
    #[inline(always)]
    fn store_partial1_complex(
        _avx: Avx,
        output: &mut [Complex<Self::ScalarType>],
        data: Self::HalfVector,
    ) {
        let [first, _]: [Complex<f32>; 2] = bytemuck::must_cast(data);
        output[0] = first;
    }
    #[inline(always)]
    fn store_partial2_complex(
        _avx: Avx,
        output: &mut [Complex<Self::ScalarType>],
        data: Self::HalfVector,
    ) {
        *output.first_chunk_mut::<2>().expect("vector output") = bytemuck::must_cast(data);
    }
    #[inline(always)]
    fn store_partial3_complex(avx: Avx, output: &mut [Complex<Self::ScalarType>], data: Self) {
        Self::store_partial2_complex(avx, output, data.lo(avx));
        Self::store_partial1_complex(avx, &mut output[2..], data.hi(avx));
    }
}

impl AvxVector for __m128 {
    const COMPLEX_PER_VECTOR: usize = 2;

    avx_op! {
        fn zero(_avx: Avx) -> __m128 {
            _mm_setzero_ps()
        }
    }
    avx_op! {
        fn half_root2(_avx: Avx) -> __m128 {
            // note: we're computing a square root here, but checking the assembly says the compiler is smart enough to turn this into a constant
            _mm_broadcast_ss(&core::f32::consts::FRAC_1_SQRT_2)
        }
    }

    avx_op! {
        fn xor(_avx: Avx, left: __m128, right: __m128) -> __m128 {
            _mm_xor_ps(left, right)
        }
    }
    avx_op! {
        fn neg(value: __m128, _avx: Avx) -> __m128 {
            _mm_xor_ps(value, _mm_broadcast_ss(&-0.0))
        }
    }
    avx_op! {
        fn add(_avx: Avx, left: __m128, right: __m128) -> __m128 {
            _mm_add_ps(left, right)
        }
    }
    avx_op! {
        fn sub(_avx: Avx, left: __m128, right: __m128) -> __m128 {
            _mm_sub_ps(left, right)
        }
    }
    avx_op! {
        fn mul(_avx: Avx, left: __m128, right: __m128) -> __m128 {
            _mm_mul_ps(left, right)
        }
    }
    avx_op! {
        fn fmadd(_avx: Avx, left: __m128, right: __m128, add: __m128) -> __m128 {
            _mm_fmadd_ps(left, right, add)
        }
    }
    avx_op! {
        fn fnmadd(_avx: Avx, left: __m128, right: __m128, add: __m128) -> __m128 {
            _mm_fnmadd_ps(left, right, add)
        }
    }
    avx_op! {
        fn fmaddsub(_avx: Avx, left: __m128, right: __m128, add: __m128) -> __m128 {
            _mm_fmaddsub_ps(left, right, add)
        }
    }
    avx_op! {
        fn fmsubadd(_avx: Avx, left: __m128, right: __m128, add: __m128) -> __m128 {
            _mm_fmsubadd_ps(left, right, add)
        }
    }

    avx_op! {
        fn reverse_complex_elements(value: __m128, _avx: Avx) -> __m128 {
            // swap the elements in-lane
            _mm_permute_ps(value, 0x4E)
        }
    }

    avx_op! {
        fn unpacklo_complex(_avx: Avx, rows: [__m128; 2]) -> __m128 {
            let row0_double = _mm_castps_pd(rows[0]);
            let row1_double = _mm_castps_pd(rows[1]);
            let unpacked = _mm_unpacklo_pd(row0_double, row1_double);
            _mm_castpd_ps(unpacked)
        }
    }
    avx_op! {
        fn unpackhi_complex(_avx: Avx, rows: [__m128; 2]) -> __m128 {
            let row0_double = _mm_castps_pd(rows[0]);
            let row1_double = _mm_castps_pd(rows[1]);
            let unpacked = _mm_unpackhi_pd(row0_double, row1_double);
            _mm_castpd_ps(unpacked)
        }
    }

    avx_op! {
        fn swap_complex_components(value: __m128, _avx: Avx) -> __m128 {
            _mm_permute_ps(value, 0xB1)
        }
    }
    avx_op! {
        fn duplicate_complex_components(value: __m128, _avx: Avx) -> (__m128, __m128) {
            (_mm_moveldup_ps(value), _mm_movehdup_ps(value))
        }
    }

    #[inline(always)]
    fn make_rotation90(avx: Avx, direction: FftDirection) -> Rotation90<Self> {
        let broadcast = match direction {
            FftDirection::Forward => Complex::new(-0.0, 0.0),
            FftDirection::Inverse => Complex::new(0.0, -0.0),
        };
        Rotation90(Self::broadcast_complex_elements(avx, broadcast))
    }
    #[inline(always)]
    fn make_mixedradix_twiddle_chunk(
        avx: Avx,
        x: usize,
        y: usize,
        len: usize,
        direction: FftDirection,
    ) -> Self {
        let twiddle_chunk =
            mixedradix_twiddles::<f32, { Self::COMPLEX_PER_VECTOR }>(x, y, len, direction);

        twiddle_chunk.as_slice().load_partial2_complex(avx, 0)
    }
    #[inline(always)]
    fn broadcast_twiddle(avx: Avx, index: usize, len: usize, direction: FftDirection) -> Self {
        Self::broadcast_complex_elements(avx, twiddles::compute_twiddle(index, len, direction))
    }

    #[inline(always)]
    fn transpose2_packed(avx: Avx, rows: [Self; 2]) -> [Self; 2] {
        Self::unpack_complex(avx, rows)
    }
    avx_op! {
        fn transpose3_packed(avx: Avx, rows: [__m128; 3]) -> [__m128; 3] {
            let unpacked0 = __m128::unpacklo_complex(avx, [rows[0], rows[1]]);
            let blended = _mm_blend_ps(rows[0], rows[2], 0x03);
            let unpacked2 = __m128::unpackhi_complex(avx, [rows[1], rows[2]]);

            [unpacked0, blended, unpacked2]
        }
    }
    #[inline(always)]
    fn transpose4_packed(avx: Avx, rows: [Self; 4]) -> [Self; 4] {
        let [unpacked0, unpacked1] = Self::unpack_complex(avx, [rows[0], rows[1]]);
        let [unpacked2, unpacked3] = Self::unpack_complex(avx, [rows[2], rows[3]]);

        [unpacked0, unpacked2, unpacked1, unpacked3]
    }
    avx_op! {
        fn transpose5_packed(avx: Avx, rows: [__m128; 5]) -> [__m128; 5] {
            [
                __m128::unpacklo_complex(avx, [rows[0], rows[1]]),
                __m128::unpacklo_complex(avx, [rows[2], rows[3]]),
                _mm_blend_ps(rows[0], rows[4], 0x03),
                __m128::unpackhi_complex(avx, [rows[1], rows[2]]),
                __m128::unpackhi_complex(avx, [rows[3], rows[4]]),
            ]
        }
    }
    #[inline(always)]
    fn transpose6_packed(avx: Avx, rows: [Self; 6]) -> [Self; 6] {
        let [unpacked0, unpacked1] = Self::unpack_complex(avx, [rows[0], rows[1]]);
        let [unpacked2, unpacked3] = Self::unpack_complex(avx, [rows[2], rows[3]]);
        let [unpacked4, unpacked5] = Self::unpack_complex(avx, [rows[4], rows[5]]);

        [
            unpacked0, unpacked2, unpacked4, unpacked1, unpacked3, unpacked5,
        ]
    }
    avx_op! {
        fn transpose7_packed(avx: Avx, rows: [__m128; 7]) -> [__m128; 7] {
            [
                __m128::unpacklo_complex(avx, [rows[0], rows[1]]),
                __m128::unpacklo_complex(avx, [rows[2], rows[3]]),
                __m128::unpacklo_complex(avx, [rows[4], rows[5]]),
                _mm_shuffle_ps(rows[6], rows[0], 0xE4),
                __m128::unpackhi_complex(avx, [rows[1], rows[2]]),
                __m128::unpackhi_complex(avx, [rows[3], rows[4]]),
                __m128::unpackhi_complex(avx, [rows[5], rows[6]]),
            ]
        }
    }
    #[inline(always)]
    fn transpose8_packed(avx: Avx, rows: [Self; 8]) -> [Self; 8] {
        let chunk0 = [rows[0], rows[1], rows[2], rows[3]];
        let chunk1 = [rows[4], rows[5], rows[6], rows[7]];

        let output0 = Self::transpose4_packed(avx, chunk0);
        let output1 = Self::transpose4_packed(avx, chunk1);

        [
            output0[0], output0[1], output1[0], output1[1], output0[2], output0[3], output1[2],
            output1[3],
        ]
    }
    avx_op! {
        fn transpose9_packed(avx: Avx, rows: [__m128; 9]) -> [__m128; 9] {
            [
                __m128::unpacklo_complex(avx, [rows[0], rows[1]]),
                __m128::unpacklo_complex(avx, [rows[2], rows[3]]),
                __m128::unpacklo_complex(avx, [rows[4], rows[5]]),
                __m128::unpacklo_complex(avx, [rows[6], rows[7]]),
                _mm_shuffle_ps(rows[8], rows[0], 0xE4),
                __m128::unpackhi_complex(avx, [rows[1], rows[2]]),
                __m128::unpackhi_complex(avx, [rows[3], rows[4]]),
                __m128::unpackhi_complex(avx, [rows[5], rows[6]]),
                __m128::unpackhi_complex(avx, [rows[7], rows[8]]),
            ]
        }
    }
    avx_op! {
        fn transpose11_packed(avx: Avx, rows: [__m128; 11]) -> [__m128; 11] {
            [
                __m128::unpacklo_complex(avx, [rows[0], rows[1]]),
                __m128::unpacklo_complex(avx, [rows[2], rows[3]]),
                __m128::unpacklo_complex(avx, [rows[4], rows[5]]),
                __m128::unpacklo_complex(avx, [rows[6], rows[7]]),
                __m128::unpacklo_complex(avx, [rows[8], rows[9]]),
                _mm_shuffle_ps(rows[10], rows[0], 0xE4),
                __m128::unpackhi_complex(avx, [rows[1], rows[2]]),
                __m128::unpackhi_complex(avx, [rows[3], rows[4]]),
                __m128::unpackhi_complex(avx, [rows[5], rows[6]]),
                __m128::unpackhi_complex(avx, [rows[7], rows[8]]),
                __m128::unpackhi_complex(avx, [rows[9], rows[10]]),
            ]
        }
    }
    #[inline(always)]
    fn transpose12_packed(avx: Avx, rows: [Self; 12]) -> [Self; 12] {
        let chunk0 = [rows[0], rows[1], rows[2], rows[3]];
        let chunk1 = [rows[4], rows[5], rows[6], rows[7]];
        let chunk2 = [rows[8], rows[9], rows[10], rows[11]];

        let output0 = Self::transpose4_packed(avx, chunk0);
        let output1 = Self::transpose4_packed(avx, chunk1);
        let output2 = Self::transpose4_packed(avx, chunk2);

        [
            output0[0], output0[1], output1[0], output1[1], output2[0], output2[1], output0[2],
            output0[3], output1[2], output1[3], output2[2], output2[3],
        ]
    }
    #[inline(always)]
    fn transpose16_packed(avx: Avx, rows: [Self; 16]) -> [Self; 16] {
        let chunk0 = [
            rows[0], rows[1], rows[2], rows[3], rows[4], rows[5], rows[6], rows[7],
        ];
        let chunk1 = [
            rows[8], rows[9], rows[10], rows[11], rows[12], rows[13], rows[14], rows[15],
        ];

        let output0 = Self::transpose8_packed(avx, chunk0);
        let output1 = Self::transpose8_packed(avx, chunk1);

        [
            output0[0], output0[1], output0[2], output0[3], output1[0], output1[1], output1[2],
            output1[3], output0[4], output0[5], output0[6], output0[7], output1[4], output1[5],
            output1[6], output1[7],
        ]
    }
}
impl AvxVector128 for __m128 {
    type FullVector = __m256;

    avx_op! {
        fn lo(_avx: Avx, input: __m256) -> __m128 {
            _mm256_castps256_ps128(input)
        }
    }
    avx_op! {
        fn hi(_avx: Avx, input: __m256) -> __m128 {
            _mm256_extractf128_ps(input, 1)
        }
    }
    avx_op! {
        fn merge(_avx: Avx, lo: __m128, hi: __m128) -> __m256 {
            _mm256_insertf128_ps(_mm256_castps128_ps256(lo), hi, 1)
        }
    }
    avx_op! {
        fn zero_extend(value: __m128, _avx: Avx) -> __m256 {
            _mm256_zextps128_ps256(value)
        }
    }
    #[inline(always)]
    fn lo_rotation(avx: Avx, input: Rotation90<Self::FullVector>) -> Rotation90<Self> {
        input.lo(avx)
    }
    avx_op! {
        fn broadcast_complex_elements(_avx: Avx, value: Complex<f32>) -> __m128 {
            _mm_set_ps(value.im, value.re, value.im, value.re)
        }
    }
    #[inline(always)]
    fn gather_partial_complex(_avx: Avx, input: &[Complex<f32>], indexes: [usize; 2]) -> Self {
        bytemuck::must_cast(indexes.map(|i| input[i]))
    }
}

impl AvxVector for __m256d {
    const COMPLEX_PER_VECTOR: usize = 2;

    avx_op! {
        fn zero(_avx: Avx) -> __m256d {
            _mm256_setzero_pd()
        }
    }
    avx_op! {
        fn half_root2(_avx: Avx) -> __m256d {
            // note: we're computing a square root here, but checking the assembly says the compiler is smart enough to turn this into a constant
            _mm256_broadcast_sd(&core::f64::consts::FRAC_1_SQRT_2)
        }
    }

    avx_op! {
        fn xor(_avx: Avx, left: __m256d, right: __m256d) -> __m256d {
            _mm256_xor_pd(left, right)
        }
    }
    avx_op! {
        fn neg(value: __m256d, _avx: Avx) -> __m256d {
            _mm256_xor_pd(value, _mm256_broadcast_sd(&-0.0))
        }
    }
    avx_op! {
        fn add(_avx: Avx, left: __m256d, right: __m256d) -> __m256d {
            _mm256_add_pd(left, right)
        }
    }
    avx_op! {
        fn sub(_avx: Avx, left: __m256d, right: __m256d) -> __m256d {
            _mm256_sub_pd(left, right)
        }
    }
    avx_op! {
        fn mul(_avx: Avx, left: __m256d, right: __m256d) -> __m256d {
            _mm256_mul_pd(left, right)
        }
    }
    avx_op! {
        fn fmadd(_avx: Avx, left: __m256d, right: __m256d, add: __m256d) -> __m256d {
            _mm256_fmadd_pd(left, right, add)
        }
    }
    avx_op! {
        fn fnmadd(_avx: Avx, left: __m256d, right: __m256d, add: __m256d) -> __m256d {
            _mm256_fnmadd_pd(left, right, add)
        }
    }
    avx_op! {
        fn fmaddsub(_avx: Avx, left: __m256d, right: __m256d, add: __m256d) -> __m256d {
            _mm256_fmaddsub_pd(left, right, add)
        }
    }
    avx_op! {
        fn fmsubadd(_avx: Avx, left: __m256d, right: __m256d, add: __m256d) -> __m256d {
            _mm256_fmsubadd_pd(left, right, add)
        }
    }

    avx_op! {
        fn reverse_complex_elements(value: __m256d, _avx: Avx) -> __m256d {
            _mm256_permute2f128_pd(value, value, 0x01)
        }
    }
    avx_op! {
        fn unpacklo_complex(_avx: Avx, rows: [__m256d; 2]) -> __m256d {
            _mm256_permute2f128_pd(rows[0], rows[1], 0x20)
        }
    }
    avx_op! {
        fn unpackhi_complex(_avx: Avx, rows: [__m256d; 2]) -> __m256d {
            _mm256_permute2f128_pd(rows[0], rows[1], 0x31)
        }
    }

    avx_op! {
        fn swap_complex_components(value: __m256d, _avx: Avx) -> __m256d {
            _mm256_permute_pd(value, 0x05)
        }
    }
    avx_op! {
        fn duplicate_complex_components(value: __m256d, _avx: Avx) -> (__m256d, __m256d) {
            (_mm256_movedup_pd(value), _mm256_permute_pd(value, 0x0F))
        }
    }

    #[inline(always)]
    fn make_rotation90(avx: Avx, direction: FftDirection) -> Rotation90<Self> {
        let broadcast = match direction {
            FftDirection::Forward => Complex::new(-0.0, 0.0),
            FftDirection::Inverse => Complex::new(0.0, -0.0),
        };
        Rotation90(Self::broadcast_complex_elements(avx, broadcast))
    }
    #[inline(always)]
    fn make_mixedradix_twiddle_chunk(
        avx: Avx,
        x: usize,
        y: usize,
        len: usize,
        direction: FftDirection,
    ) -> Self {
        let twiddle_chunk =
            mixedradix_twiddles::<f64, { Self::COMPLEX_PER_VECTOR }>(x, y, len, direction);

        twiddle_chunk.as_slice().load_complex(avx, 0)
    }
    #[inline(always)]
    fn broadcast_twiddle(avx: Avx, index: usize, len: usize, direction: FftDirection) -> Self {
        Self::broadcast_complex_elements(avx, twiddles::compute_twiddle(index, len, direction))
    }

    #[inline(always)]
    fn transpose2_packed(avx: Avx, rows: [Self; 2]) -> [Self; 2] {
        Self::unpack_complex(avx, rows)
    }
    avx_op! {
        fn transpose3_packed(avx: Avx, rows: [__m256d; 3]) -> [__m256d; 3] {
            let unpacked0 = __m256d::unpacklo_complex(avx, [rows[0], rows[1]]);
            let blended = _mm256_blend_pd(rows[0], rows[2], 0x03);
            let unpacked2 = __m256d::unpackhi_complex(avx, [rows[1], rows[2]]);

            [unpacked0, blended, unpacked2]
        }
    }
    #[inline(always)]
    fn transpose4_packed(avx: Avx, rows: [Self; 4]) -> [Self; 4] {
        let [unpacked0, unpacked1] = Self::unpack_complex(avx, [rows[0], rows[1]]);
        let [unpacked2, unpacked3] = Self::unpack_complex(avx, [rows[2], rows[3]]);

        [unpacked0, unpacked2, unpacked1, unpacked3]
    }
    avx_op! {
        fn transpose5_packed(avx: Avx, rows: [__m256d; 5]) -> [__m256d; 5] {
            [
                __m256d::unpacklo_complex(avx, [rows[0], rows[1]]),
                __m256d::unpacklo_complex(avx, [rows[2], rows[3]]),
                _mm256_blend_pd(rows[0], rows[4], 0x03),
                __m256d::unpackhi_complex(avx, [rows[1], rows[2]]),
                __m256d::unpackhi_complex(avx, [rows[3], rows[4]]),
            ]
        }
    }
    #[inline(always)]
    fn transpose6_packed(avx: Avx, rows: [Self; 6]) -> [Self; 6] {
        let [unpacked0, unpacked1] = Self::unpack_complex(avx, [rows[0], rows[1]]);
        let [unpacked2, unpacked3] = Self::unpack_complex(avx, [rows[2], rows[3]]);
        let [unpacked4, unpacked5] = Self::unpack_complex(avx, [rows[4], rows[5]]);

        [
            unpacked0, unpacked2, unpacked4, unpacked1, unpacked3, unpacked5,
        ]
    }
    avx_op! {
        fn transpose7_packed(avx: Avx, rows: [__m256d; 7]) -> [__m256d; 7] {
            [
                __m256d::unpacklo_complex(avx, [rows[0], rows[1]]),
                __m256d::unpacklo_complex(avx, [rows[2], rows[3]]),
                __m256d::unpacklo_complex(avx, [rows[4], rows[5]]),
                _mm256_blend_pd(rows[0], rows[6], 0x03),
                __m256d::unpackhi_complex(avx, [rows[1], rows[2]]),
                __m256d::unpackhi_complex(avx, [rows[3], rows[4]]),
                __m256d::unpackhi_complex(avx, [rows[5], rows[6]]),
            ]
        }
    }
    #[inline(always)]
    fn transpose8_packed(avx: Avx, rows: [Self; 8]) -> [Self; 8] {
        let chunk0 = [rows[0], rows[1], rows[2], rows[3]];
        let chunk1 = [rows[4], rows[5], rows[6], rows[7]];

        let output0 = Self::transpose4_packed(avx, chunk0);
        let output1 = Self::transpose4_packed(avx, chunk1);

        [
            output0[0], output0[1], output1[0], output1[1], output0[2], output0[3], output1[2],
            output1[3],
        ]
    }
    avx_op! {
        fn transpose9_packed(_avx: Avx, rows: [__m256d; 9]) -> [__m256d; 9] {
            [
                _mm256_permute2f128_pd(rows[0], rows[1], 0x20),
                _mm256_permute2f128_pd(rows[2], rows[3], 0x20),
                _mm256_permute2f128_pd(rows[4], rows[5], 0x20),
                _mm256_permute2f128_pd(rows[6], rows[7], 0x20),
                _mm256_permute2f128_pd(rows[8], rows[0], 0x30),
                _mm256_permute2f128_pd(rows[1], rows[2], 0x31),
                _mm256_permute2f128_pd(rows[3], rows[4], 0x31),
                _mm256_permute2f128_pd(rows[5], rows[6], 0x31),
                _mm256_permute2f128_pd(rows[7], rows[8], 0x31),
            ]
        }
    }
    avx_op! {
        fn transpose11_packed(_avx: Avx, rows: [__m256d; 11]) -> [__m256d; 11] {
            [
                _mm256_permute2f128_pd(rows[0], rows[1], 0x20),
                _mm256_permute2f128_pd(rows[2], rows[3], 0x20),
                _mm256_permute2f128_pd(rows[4], rows[5], 0x20),
                _mm256_permute2f128_pd(rows[6], rows[7], 0x20),
                _mm256_permute2f128_pd(rows[8], rows[9], 0x20),
                _mm256_permute2f128_pd(rows[10], rows[0], 0x30),
                _mm256_permute2f128_pd(rows[1], rows[2], 0x31),
                _mm256_permute2f128_pd(rows[3], rows[4], 0x31),
                _mm256_permute2f128_pd(rows[5], rows[6], 0x31),
                _mm256_permute2f128_pd(rows[7], rows[8], 0x31),
                _mm256_permute2f128_pd(rows[9], rows[10], 0x31),
            ]
        }
    }
    #[inline(always)]
    fn transpose12_packed(avx: Avx, rows: [Self; 12]) -> [Self; 12] {
        let chunk0 = [rows[0], rows[1], rows[2], rows[3]];
        let chunk1 = [rows[4], rows[5], rows[6], rows[7]];
        let chunk2 = [rows[8], rows[9], rows[10], rows[11]];

        let output0 = Self::transpose4_packed(avx, chunk0);
        let output1 = Self::transpose4_packed(avx, chunk1);
        let output2 = Self::transpose4_packed(avx, chunk2);

        [
            output0[0], output0[1], output1[0], output1[1], output2[0], output2[1], output0[2],
            output0[3], output1[2], output1[3], output2[2], output2[3],
        ]
    }
    #[inline(always)]
    fn transpose16_packed(avx: Avx, rows: [Self; 16]) -> [Self; 16] {
        let chunk0 = [
            rows[0], rows[1], rows[2], rows[3], rows[4], rows[5], rows[6], rows[7],
        ];
        let chunk1 = [
            rows[8], rows[9], rows[10], rows[11], rows[12], rows[13], rows[14], rows[15],
        ];

        let output0 = Self::transpose8_packed(avx, chunk0);
        let output1 = Self::transpose8_packed(avx, chunk1);

        [
            output0[0], output0[1], output0[2], output0[3], output1[0], output1[1], output1[2],
            output1[3], output0[4], output0[5], output0[6], output0[7], output1[4], output1[5],
            output1[6], output1[7],
        ]
    }
}
impl AvxVector256 for __m256d {
    type ScalarType = f64;
    type HalfVector = __m128d;

    avx_op! {
        fn lo(value: __m256d, _avx: Avx) -> __m128d {
            _mm256_castpd256_pd128(value)
        }
    }
    avx_op! {
        fn hi(value: __m256d, _avx: Avx) -> __m128d {
            _mm256_extractf128_pd(value, 1)
        }
    }
    avx_op! {
        fn merge(_avx: Avx, lo: __m128d, hi: __m128d) -> __m256d {
            _mm256_insertf128_pd(_mm256_castpd128_pd256(lo), hi, 1)
        }
    }

    avx_op! {
        fn broadcast_complex_elements(_avx: Avx, value: Complex<f64>) -> __m256d {
            _mm256_set_pd(value.im, value.re, value.im, value.re)
        }
    }

    #[inline(always)]
    fn load_complex(_avx: Avx, input: &[Complex<Self::ScalarType>]) -> Self {
        bytemuck::must_cast(*input.first_chunk::<2>().expect("vector input"))
    }
    #[inline(always)]
    fn store_complex(_avx: Avx, output: &mut [Complex<Self::ScalarType>], data: Self) {
        *output.first_chunk_mut::<2>().expect("vector output") = bytemuck::must_cast(data);
    }
    #[inline(always)]
    fn gather_complex(_avx: Avx, input: &[Complex<f64>], indexes: [usize; 4]) -> Self {
        bytemuck::must_cast([input[indexes[0]], input[indexes[2]]])
    }
    #[inline(always)]
    fn load_partial1_complex(_avx: Avx, input: &[Complex<Self::ScalarType>]) -> Self::HalfVector {
        bytemuck::must_cast(*input.first_chunk::<1>().expect("vector input"))
    }
    #[inline(always)]
    fn load_partial2_complex(_avx: Avx, _input: &[Complex<Self::ScalarType>]) -> Self::HalfVector {
        unimplemented!("Impossible to do a partial load of 2 complex f64's")
    }
    #[inline(always)]
    fn load_partial3_complex(_avx: Avx, _input: &[Complex<Self::ScalarType>]) -> Self {
        unimplemented!("Impossible to do a partial load of 3 complex f64's")
    }
    #[inline(always)]
    fn store_partial1_complex(
        _avx: Avx,
        output: &mut [Complex<Self::ScalarType>],
        data: Self::HalfVector,
    ) {
        *output.first_chunk_mut::<1>().expect("vector output") = bytemuck::must_cast(data);
    }
    #[inline(always)]
    fn store_partial2_complex(
        _avx: Avx,
        _output: &mut [Complex<Self::ScalarType>],
        _data: Self::HalfVector,
    ) {
        unimplemented!("Impossible to do a partial store of 2 complex f64's")
    }
    #[inline(always)]
    fn store_partial3_complex(_avx: Avx, _output: &mut [Complex<Self::ScalarType>], _data: Self) {
        unimplemented!("Impossible to do a partial store of 3 complex f64's")
    }
}

impl AvxVector for __m128d {
    const COMPLEX_PER_VECTOR: usize = 1;

    avx_op! {
        fn zero(_avx: Avx) -> __m128d {
            _mm_setzero_pd()
        }
    }
    avx_op! {
        fn half_root2(_avx: Avx) -> __m128d {
            // note: we're computing a square root here, but checking the assembly says the compiler is smart enough to turn this into a constant
            _mm_set1_pd(core::f64::consts::FRAC_1_SQRT_2)
        }
    }

    avx_op! {
        fn xor(_avx: Avx, left: __m128d, right: __m128d) -> __m128d {
            _mm_xor_pd(left, right)
        }
    }
    avx_op! {
        fn neg(value: __m128d, _avx: Avx) -> __m128d {
            _mm_xor_pd(value, _mm_set1_pd(-0.0))
        }
    }
    avx_op! {
        fn add(_avx: Avx, left: __m128d, right: __m128d) -> __m128d {
            _mm_add_pd(left, right)
        }
    }
    avx_op! {
        fn sub(_avx: Avx, left: __m128d, right: __m128d) -> __m128d {
            _mm_sub_pd(left, right)
        }
    }
    avx_op! {
        fn mul(_avx: Avx, left: __m128d, right: __m128d) -> __m128d {
            _mm_mul_pd(left, right)
        }
    }
    avx_op! {
        fn fmadd(_avx: Avx, left: __m128d, right: __m128d, add: __m128d) -> __m128d {
            _mm_fmadd_pd(left, right, add)
        }
    }
    avx_op! {
        fn fnmadd(_avx: Avx, left: __m128d, right: __m128d, add: __m128d) -> __m128d {
            _mm_fnmadd_pd(left, right, add)
        }
    }
    avx_op! {
        fn fmaddsub(_avx: Avx, left: __m128d, right: __m128d, add: __m128d) -> __m128d {
            _mm_fmaddsub_pd(left, right, add)
        }
    }
    avx_op! {
        fn fmsubadd(_avx: Avx, left: __m128d, right: __m128d, add: __m128d) -> __m128d {
            _mm_fmsubadd_pd(left, right, add)
        }
    }

    #[inline(always)]
    fn reverse_complex_elements(self, _avx: Avx) -> Self {
        // nothing to reverse
        self
    }
    #[inline(always)]
    fn unpacklo_complex(_avx: Avx, _rows: [Self; 2]) -> Self {
        unimplemented!(); // this operation doesn't make sense with one element. TODO: I don't know if it would be more useful to error here or to just return the inputs unchanged. If returning the inputs is useful, do that.
    }
    #[inline(always)]
    fn unpackhi_complex(_avx: Avx, _rows: [Self; 2]) -> Self {
        unimplemented!(); // this operation doesn't make sense with one element. TODO: I don't know if it would be more useful to error here or to just return the inputs unchanged. If returning the inputs is useful, do that.
    }

    avx_op! {
        fn swap_complex_components(value: __m128d, _avx: Avx) -> __m128d {
            _mm_permute_pd(value, 0x01)
        }
    }
    avx_op! {
        fn duplicate_complex_components(value: __m128d, _avx: Avx) -> (__m128d, __m128d) {
            (_mm_movedup_pd(value), _mm_permute_pd(value, 0x03))
        }
    }

    #[inline(always)]
    fn make_rotation90(avx: Avx, direction: FftDirection) -> Rotation90<Self> {
        let broadcast = match direction {
            FftDirection::Forward => Complex::new(-0.0, 0.0),
            FftDirection::Inverse => Complex::new(0.0, -0.0),
        };
        Rotation90(Self::broadcast_complex_elements(avx, broadcast))
    }
    #[inline(always)]
    fn make_mixedradix_twiddle_chunk(
        avx: Avx,
        x: usize,
        y: usize,
        len: usize,
        direction: FftDirection,
    ) -> Self {
        let twiddle_chunk =
            mixedradix_twiddles::<f64, { Self::COMPLEX_PER_VECTOR }>(x, y, len, direction);

        twiddle_chunk.as_slice().load_partial1_complex(avx, 0)
    }
    #[inline(always)]
    fn broadcast_twiddle(avx: Avx, index: usize, len: usize, direction: FftDirection) -> Self {
        Self::broadcast_complex_elements(avx, twiddles::compute_twiddle(index, len, direction))
    }

    #[inline(always)]
    fn transpose2_packed(_avx: Avx, rows: [Self; 2]) -> [Self; 2] {
        rows
    }
    #[inline(always)]
    fn transpose3_packed(_avx: Avx, rows: [Self; 3]) -> [Self; 3] {
        rows
    }
    #[inline(always)]
    fn transpose4_packed(_avx: Avx, rows: [Self; 4]) -> [Self; 4] {
        rows
    }
    #[inline(always)]
    fn transpose5_packed(_avx: Avx, rows: [Self; 5]) -> [Self; 5] {
        rows
    }
    #[inline(always)]
    fn transpose6_packed(_avx: Avx, rows: [Self; 6]) -> [Self; 6] {
        rows
    }
    #[inline(always)]
    fn transpose7_packed(_avx: Avx, rows: [Self; 7]) -> [Self; 7] {
        rows
    }
    #[inline(always)]
    fn transpose8_packed(_avx: Avx, rows: [Self; 8]) -> [Self; 8] {
        rows
    }
    #[inline(always)]
    fn transpose9_packed(_avx: Avx, rows: [Self; 9]) -> [Self; 9] {
        rows
    }
    #[inline(always)]
    fn transpose11_packed(_avx: Avx, rows: [Self; 11]) -> [Self; 11] {
        rows
    }
    #[inline(always)]
    fn transpose12_packed(_avx: Avx, rows: [Self; 12]) -> [Self; 12] {
        rows
    }
    #[inline(always)]
    fn transpose16_packed(_avx: Avx, rows: [Self; 16]) -> [Self; 16] {
        rows
    }
}
impl AvxVector128 for __m128d {
    type FullVector = __m256d;

    avx_op! {
        fn lo(_avx: Avx, input: __m256d) -> __m128d {
            _mm256_castpd256_pd128(input)
        }
    }
    avx_op! {
        fn hi(_avx: Avx, input: __m256d) -> __m128d {
            _mm256_extractf128_pd(input, 1)
        }
    }
    avx_op! {
        fn merge(_avx: Avx, lo: __m128d, hi: __m128d) -> __m256d {
            _mm256_insertf128_pd(_mm256_castpd128_pd256(lo), hi, 1)
        }
    }
    avx_op! {
        fn zero_extend(value: __m128d, _avx: Avx) -> __m256d {
            _mm256_zextpd128_pd256(value)
        }
    }
    #[inline(always)]
    fn lo_rotation(avx: Avx, input: Rotation90<Self::FullVector>) -> Rotation90<Self> {
        input.lo(avx)
    }
    avx_op! {
        fn broadcast_complex_elements(_avx: Avx, value: Complex<f64>) -> __m128d {
            _mm_set_pd(value.im, value.re)
        }
    }
    #[inline(always)]
    fn gather_partial_complex(_avx: Avx, input: &[Complex<f64>], indexes: [usize; 2]) -> Self {
        bytemuck::must_cast(input[indexes[0]])
    }
}

/// Slice indexing checks the starting offset. The load or store checks
/// the number of complex pairs required for its vector width.
pub trait AvxArray<T: AvxNum>: Deref {
    fn input(&self) -> &[Complex<T>];
    #[inline(always)]
    fn load_complex(&self, avx: Avx, index: usize) -> T::VectorType {
        T::VectorType::load_complex(avx, &self.input()[index..])
    }
    #[inline(always)]
    fn load_partial1_complex(
        &self,
        avx: Avx,
        index: usize,
    ) -> <T::VectorType as AvxVector256>::HalfVector {
        T::VectorType::load_partial1_complex(avx, &self.input()[index..])
    }
    #[inline(always)]
    fn load_partial2_complex(
        &self,
        avx: Avx,
        index: usize,
    ) -> <T::VectorType as AvxVector256>::HalfVector {
        T::VectorType::load_partial2_complex(avx, &self.input()[index..])
    }
    #[inline(always)]
    fn load_partial3_complex(&self, avx: Avx, index: usize) -> T::VectorType {
        T::VectorType::load_partial3_complex(avx, &self.input()[index..])
    }
}
pub trait AvxArrayMut<T: AvxNum>: AvxArray<T> + DerefMut {
    fn output(&mut self) -> &mut [Complex<T>];
    #[inline(always)]
    fn store_complex(&mut self, avx: Avx, data: T::VectorType, index: usize) {
        T::VectorType::store_complex(avx, &mut self.output()[index..], data)
    }
    #[inline(always)]
    fn store_partial1_complex(
        &mut self,
        avx: Avx,
        data: <T::VectorType as AvxVector256>::HalfVector,
        index: usize,
    ) {
        T::VectorType::store_partial1_complex(avx, &mut self.output()[index..], data)
    }
    #[inline(always)]
    fn store_partial2_complex(
        &mut self,
        avx: Avx,
        data: <T::VectorType as AvxVector256>::HalfVector,
        index: usize,
    ) {
        T::VectorType::store_partial2_complex(avx, &mut self.output()[index..], data)
    }
    #[inline(always)]
    fn store_partial3_complex(&mut self, avx: Avx, data: T::VectorType, index: usize) {
        T::VectorType::store_partial3_complex(avx, &mut self.output()[index..], data)
    }
}
impl<T: AvxNum> AvxArray<T> for &[Complex<T>] {
    #[inline(always)]
    fn input(&self) -> &[Complex<T>] {
        self
    }
}
impl<T: AvxNum> AvxArray<T> for &mut [Complex<T>] {
    #[inline(always)]
    fn input(&self) -> &[Complex<T>] {
        self
    }
}
impl<T: AvxNum> AvxArrayMut<T> for &mut [Complex<T>] {
    #[inline(always)]
    fn output(&mut self) -> &mut [Complex<T>] {
        self
    }
}
impl<T: AvxNum> AvxArray<T> for DoubleBuf<'_, T> {
    #[inline(always)]
    fn input(&self) -> &[Complex<T>] {
        self.input
    }
}
impl<T: AvxNum> AvxArrayMut<T> for DoubleBuf<'_, T> {
    #[inline(always)]
    fn output(&mut self) -> &mut [Complex<T>] {
        self.output
    }
}

// A custom butterfly-16 function that calls a lambda to load/store data instead of taking an array
// This is particularly useful for butterfly 16, because the whole problem doesn't fit into registers, and the compiler isn't smart enough to only load data when it's needed
// So the version that takes an array ends up loading data and immediately re-storing it on the stack. By lazily loading and storing exactly when we need to, we can avoid some data reshuffling
macro_rules! column_butterfly16_loadfn{
    ($load_expr: expr, $store_expr: expr, $twiddles: expr, $rotation: expr) => (
        // Size-4 FFTs down the columns
        let input1 = [$load_expr(1), $load_expr(5), $load_expr(9), $load_expr(13)];
        let mut mid1 = AvxVector::column_butterfly4(avx(), input1, $rotation);

        mid1[1] = AvxVector::mul_complex(avx(), mid1[1], $twiddles[0]);
        mid1[2] = avx_vector::apply_butterfly8_twiddle1(avx(), mid1[2], $rotation);
        mid1[3] = AvxVector::mul_complex(avx(), mid1[3], $twiddles[1]);

        let input2 = [$load_expr(2), $load_expr(6), $load_expr(10), $load_expr(14)];
        let mut mid2 = AvxVector::column_butterfly4(avx(), input2, $rotation);

        mid2[1] = avx_vector::apply_butterfly8_twiddle1(avx(), mid2[1], $rotation);
        mid2[2] = mid2[2].rotate90(avx(), $rotation);
        mid2[3] = avx_vector::apply_butterfly8_twiddle3(avx(), mid2[3], $rotation);

        let input3 = [$load_expr(3), $load_expr(7), $load_expr(11), $load_expr(15)];
        let mut mid3 = AvxVector::column_butterfly4(avx(), input3, $rotation);

        mid3[1] = AvxVector::mul_complex(avx(), mid3[1], $twiddles[1]);
        mid3[2] = avx_vector::apply_butterfly8_twiddle3(avx(), mid3[2], $rotation);
        mid3[3] = AvxVector::mul_complex(avx(), mid3[3], $twiddles[0].neg(avx()));

        // do the first row last, because it doesn't need twiddles and therefore requires fewer intermediates
        let input0 = [$load_expr(0), $load_expr(4), $load_expr(8), $load_expr(12)];
        let mid0     = AvxVector::column_butterfly4(avx(), input0, $rotation);

        // All of the data is now in the right format to just do a bunch of butterfly 8's.
        // Write the data out to the final output as we go so that the compiler can stop worrying about finding stack space for it
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "The largest index is 3 + 12, the final element of this 16-point butterfly."
        )]
        for i in 0..4 {
            let output = AvxVector::column_butterfly4(avx(), [mid0[i], mid1[i], mid2[i], mid3[i]], $rotation);
            $store_expr(output[0], i);
            $store_expr(output[1], i + 4);
            $store_expr(output[2], i + 8);
            $store_expr(output[3], i + 12);
        }
    )
}

// A custom butterfly-32 function that calls a lambda to load/store data instead of taking an array
// This is particularly useful for butterfly 32, because the whole problem doesn't fit into registers, and the compiler isn't smart enough to only load data when it's needed
// So the version that takes an array ends up loading data and immediately re-storing it on the stack. By lazily loading and storing exactly when we need to, we can avoid some data reshuffling
macro_rules! column_butterfly32_loadfn{
    ($load_expr: expr, $store_expr: expr, $twiddles: expr, $rotation: expr) => (
        // Size-4 FFTs down the columns
        let input1 = [$load_expr(1), $load_expr(9), $load_expr(17), $load_expr(25)];
        let mut mid1     = AvxVector::column_butterfly4(avx(), input1, $rotation);

        mid1[1] = AvxVector::mul_complex(avx(), mid1[1], $twiddles[0]);
        mid1[2] = AvxVector::mul_complex(avx(), mid1[2], $twiddles[1]);
        mid1[3] = AvxVector::mul_complex(avx(), mid1[3], $twiddles[2]);

        let input2 = [$load_expr(2), $load_expr(10), $load_expr(18), $load_expr(26)];
        let mut mid2     = AvxVector::column_butterfly4(avx(), input2, $rotation);

        mid2[1] = AvxVector::mul_complex(avx(), mid2[1], $twiddles[1]);
        mid2[2] = avx_vector::apply_butterfly8_twiddle1(avx(), mid2[2], $rotation);
        mid2[3] = AvxVector::mul_complex(avx(), mid2[3], $twiddles[4]);

        let input3 = [$load_expr(3), $load_expr(11), $load_expr(19), $load_expr(27)];
        let mut mid3     = AvxVector::column_butterfly4(avx(), input3, $rotation);

        mid3[1] = AvxVector::mul_complex(avx(), mid3[1], $twiddles[2]);
        mid3[2] = AvxVector::mul_complex(avx(), mid3[2], $twiddles[4]);
        mid3[3] = AvxVector::mul_complex(avx(), mid3[3], $twiddles[0].rotate90(avx(), $rotation));

        let input4 = [$load_expr(4), $load_expr(12), $load_expr(20), $load_expr(28)];
        let mut mid4     = AvxVector::column_butterfly4(avx(), input4, $rotation);

        mid4[1] = avx_vector::apply_butterfly8_twiddle1(avx(), mid4[1], $rotation);
        mid4[2] = mid4[2].rotate90(avx(), $rotation);
        mid4[3] = avx_vector::apply_butterfly8_twiddle3(avx(), mid4[3], $rotation);

        let input5 = [$load_expr(5), $load_expr(13), $load_expr(21), $load_expr(29)];
        let mut mid5     = AvxVector::column_butterfly4(avx(), input5, $rotation);

        mid5[1] = AvxVector::mul_complex(avx(), mid5[1], $twiddles[3]);
        mid5[2] = AvxVector::mul_complex(avx(), mid5[2], $twiddles[1].rotate90(avx(), $rotation));
        mid5[3] = AvxVector::mul_complex(avx(), mid5[3], $twiddles[5].rotate90(avx(), $rotation));

        let input6 = [$load_expr(6), $load_expr(14), $load_expr(22), $load_expr(30)];
        let mut mid6     = AvxVector::column_butterfly4(avx(), input6, $rotation);

        mid6[1] = AvxVector::mul_complex(avx(), mid6[1], $twiddles[4]);
        mid6[2] = avx_vector::apply_butterfly8_twiddle3(avx(), mid6[2], $rotation);
        mid6[3] = AvxVector::mul_complex(avx(), mid6[3], $twiddles[1].neg(avx()));

        let input7 = [$load_expr(7), $load_expr(15), $load_expr(23), $load_expr(31)];
        let mut mid7     = AvxVector::column_butterfly4(avx(), input7, $rotation);

        mid7[1] = AvxVector::mul_complex(avx(), mid7[1], $twiddles[5]);
        mid7[2] = AvxVector::mul_complex(avx(), mid7[2], $twiddles[4].rotate90(avx(), $rotation));
        mid7[3] = AvxVector::mul_complex(avx(), mid7[3], $twiddles[3].neg(avx()));

        let input0 = [$load_expr(0), $load_expr(8), $load_expr(16), $load_expr(24)];
        let mid0     = AvxVector::column_butterfly4(avx(), input0, $rotation);

        // All of the data is now in the right format to just do a bunch of butterfly 8's in a loop.
        // Write the data out to the final output as we go so that the compiler can stop worrying about finding stack space for it
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "The largest index is 3 + 28, the final element of this 32-point butterfly."
        )]
        for i in 0..4 {
            let output = AvxVector::column_butterfly8(avx(), [mid0[i], mid1[i], mid2[i], mid3[i], mid4[i], mid5[i], mid6[i], mid7[i]], $rotation);
            $store_expr(output[0], i);
            $store_expr(output[1], i + 4);
            $store_expr(output[2], i + 8);
            $store_expr(output[3], i + 12);
            $store_expr(output[4], i + 16);
            $store_expr(output[5], i + 20);
            $store_expr(output[6], i + 24);
            $store_expr(output[7], i + 28);
        }
    )
}

/// Multiply the complex numbers in `left` by the complex numbers in `right`.
/// This is exactly the same as `mul_complex` in `AvxVector`, but this implementation also conjugates the `left` input before multiplying
#[inline(always)]
#[target_feature(enable = "avx,fma")]
fn mul_complex_conjugated<V: AvxVector>(left: V, right: V) -> V {
    // Extract the real and imaginary components from left into 2 separate registers
    let (left_real, left_imag) = V::duplicate_complex_components(left, avx());

    // create a shuffled version of right where the imaginary values are swapped with the reals
    let right_shuffled = V::swap_complex_components(right, avx());

    // multiply our duplicated imaginary left vector by our shuffled right vector. that will give us the right side of the traditional complex multiplication formula
    let output_right = V::mul(avx(), left_imag, right_shuffled);

    // use a FMA instruction to multiply together left side of the complex multiplication formula, then alternatingly add and subtract the left side from the right
    // By using subadd instead of addsub, we can conjugate the left side for free.
    V::fmsubadd(avx(), left_real, right, output_right)
}

// compute buffer[i] = buffer[i].conj() * multiplier[i] pairwise complex multiplication for each element.
#[target_feature(enable = "avx", enable = "fma")]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The vector width is 2 or 4. Full vectors and their remainder partition the sample slice."
)]
pub fn pairwise_complex_mul_assign_conjugated<T: AvxNum>(
    mut buffer: &mut [Complex<T>],
    multiplier: &[T::VectorType],
) {
    assert!(multiplier.len() * T::VectorType::COMPLEX_PER_VECTOR >= buffer.len()); // Assert to convince the compiler to omit bounds checks inside the loop

    for (i, mut buffer_chunk) in buffer
        .chunks_exact_mut(T::VectorType::COMPLEX_PER_VECTOR)
        .enumerate()
    {
        let left = buffer_chunk.load_complex(avx(), 0);

        // Do a complex multiplication between `left` and `right`
        let product = mul_complex_conjugated(left, multiplier[i]);

        // Store the result
        buffer_chunk.store_complex(avx(), product, 0);
    }

    // Process the remainder, if there is one
    let remainder_count = buffer.len() % T::VectorType::COMPLEX_PER_VECTOR;
    if remainder_count > 0 {
        let remainder_index = buffer.len() - remainder_count;
        let remainder_multiplier = multiplier
            .last()
            .expect("A nonempty tail requires a final multiplier");
        match remainder_count {
            1 => {
                let left = buffer.load_partial1_complex(avx(), remainder_index);
                let product = mul_complex_conjugated(left, remainder_multiplier.lo(avx()));
                buffer.store_partial1_complex(avx(), product, remainder_index);
            }
            2 => {
                let left = buffer.load_partial2_complex(avx(), remainder_index);
                let product = mul_complex_conjugated(left, remainder_multiplier.lo(avx()));
                buffer.store_partial2_complex(avx(), product, remainder_index);
            }
            3 => {
                let left = buffer.load_partial3_complex(avx(), remainder_index);
                let product = mul_complex_conjugated(left, *remainder_multiplier);
                buffer.store_partial3_complex(avx(), product, remainder_index);
            }
            _ => unreachable!(),
        }
    }
}

// compute output[i] = input[i].conj() * multiplier[i] pairwise complex multiplication for each element.
#[target_feature(enable = "avx", enable = "fma")]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The vector width is 2 or 4. Full vectors and their remainder partition the sample slice."
)]
pub fn pairwise_complex_mul_conjugated<T: AvxNum>(
    input: &[Complex<T>],
    mut output: &mut [Complex<T>],
    multiplier: &[T::VectorType],
) {
    assert!(
        multiplier.len() * T::VectorType::COMPLEX_PER_VECTOR >= input.len(),
        "multiplier len = {}, input len = {}",
        multiplier.len(),
        input.len()
    ); // Assert to convince the compiler to omit bounds checks inside the loop
    assert_eq!(input.len(), output.len()); // Assert to convince the compiler to omit bounds checks inside the loop
    let main_loop_count = input.len() / T::VectorType::COMPLEX_PER_VECTOR;
    let remainder_count = input.len() % T::VectorType::COMPLEX_PER_VECTOR;

    for (i, m) in multiplier[..main_loop_count].iter().enumerate() {
        let left = input.load_complex(avx(), i * T::VectorType::COMPLEX_PER_VECTOR);

        // Do a complex multiplication between `left` and `right`
        let product = mul_complex_conjugated(left, *m);

        // Store the result
        output.store_complex(avx(), product, i * T::VectorType::COMPLEX_PER_VECTOR);
    }

    // Process the remainder, if there is one
    if remainder_count > 0 {
        let remainder_index = input.len() - remainder_count;
        let remainder_multiplier = multiplier
            .last()
            .expect("A nonempty tail requires a final multiplier");
        match remainder_count {
            1 => {
                let left = input.load_partial1_complex(avx(), remainder_index);
                let product = mul_complex_conjugated(left, remainder_multiplier.lo(avx()));
                output.store_partial1_complex(avx(), product, remainder_index);
            }
            2 => {
                let left = input.load_partial2_complex(avx(), remainder_index);
                let product = mul_complex_conjugated(left, remainder_multiplier.lo(avx()));
                output.store_partial2_complex(avx(), product, remainder_index);
            }
            3 => {
                let left = input.load_partial3_complex(avx(), remainder_index);
                let product = mul_complex_conjugated(left, *remainder_multiplier);
                output.store_partial3_complex(avx(), product, remainder_index);
            }
            _ => unreachable!(),
        }
    }
}
