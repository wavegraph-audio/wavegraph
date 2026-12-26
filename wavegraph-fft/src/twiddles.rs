use crate::{FftDirection, FftNum};
use num_complex::Complex;

#[cfg(feature = "alloc")]
use strength_reduce::{StrengthReducedU64, StrengthReducedU128};

/// Evaluate exp(-2 pi i k/N) in f64 and conjugate for the inverse.
#[allow(
    clippy::cast_precision_loss,
    reason = "twiddle angles are approximate, with integer indices exact through 2^53"
)]
pub fn compute_twiddle<T: FftNum>(
    index: usize,
    fft_len: usize,
    direction: FftDirection,
) -> Complex<T> {
    let constant = -2f64 * core::f64::consts::PI / fft_len as f64;
    let angle = constant * index as f64;

    // Euler's formula gives the real and imaginary lanes as cos(angle)
    // and sin(angle). The Float implementation uses libm without std.
    let (sin, cos) = num_traits::Float::sin_cos(angle);
    let result = Complex {
        re: T::from_f64(cos).expect("cosine is representable by an FFT scalar"),
        im: T::from_f64(sin).expect("sine is representable by an FFT scalar"),
    };

    match direction {
        FftDirection::Forward => result,
        FftDirection::Inverse => result.conj(),
    }
}

#[cfg(feature = "alloc")]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the square is widened and the checked chirp period is positive"
)]
pub fn fill_bluesteins_twiddles<T: FftNum>(
    destination: &mut [Complex<T>],
    direction: FftDirection,
) {
    if destination.is_empty() {
        return;
    }
    let twice_len = destination
        .len()
        .checked_mul(2)
        .expect("twice the chirp length fits usize");

    // Bluestein's chirp exp(-i*pi*k^2/N) is a twiddle of length 2N.
    // Reduce k^2 modulo 2N before converting to float so large indices
    // retain their low bits. Only the largest plans need a 128-bit square.
    if u32::try_from(destination.len()).is_ok() {
        let period = StrengthReducedU64::new(twice_len as u64);
        for (i, e) in destination.iter_mut().enumerate() {
            let index = (i as u64).pow(2) % period;
            *e = compute_twiddle(
                usize::try_from(index).expect("index is below 2N"),
                twice_len,
                direction,
            );
        }
    } else {
        let period = StrengthReducedU128::new(twice_len as u128);
        for (i, e) in destination.iter_mut().enumerate() {
            let index = (i as u128).pow(2) % period;
            *e = compute_twiddle(
                usize::try_from(index).expect("index is below 2N"),
                twice_len,
                direction,
            );
        }
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "a quarter turn negates one floating point component"
)]
pub fn rotate_90<T: FftNum>(value: Complex<T>, direction: FftDirection) -> Complex<T> {
    match direction {
        FftDirection::Forward => Complex {
            re: value.im,
            im: -value.re,
        },
        FftDirection::Inverse => Complex {
            re: -value.im,
            im: value.re,
        },
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "compare a floating point rotation with a complex product"
    )]
    fn test_rotate() {
        let value = Complex::new(9.1_f64, 2.2);
        for direction in [FftDirection::Forward, FftDirection::Inverse] {
            let rotated = rotate_90(value, direction);
            let expected = value * compute_twiddle(1, 4, direction);
            assert!((rotated - expected).norm() < 1e-12);
        }
    }
}
