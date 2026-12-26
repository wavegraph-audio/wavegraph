//! Compile-time FFT roots for read-only storage.
//!
//! Adapted from the [AC791N FFT table generators](https://github.com/micrubdev/ac791n-fft/blob/49eda7b30c0d2197e81a6a859333d5fb7d309ee9/src/fft256.rs#L27-L129).
//! Integer reflections restrict the Taylor series to one eighth of a turn
//! and keep the axes exact in both floating-point formats.

#![forbid(unsafe_code)]

use num_complex::Complex;

/// The first half of the forward roots for a power-of-two FFT.
///
/// For `N = 2 * HALF`, entry `k` holds `exp(-2 pi i k / N)`. Adding
/// `N/2` to `k` negates the root, so the second half needs no storage.
/// Conjugation gives the inverse roots. Declare the table as a `static`
/// to compute it once at compile time and share it by reference.
///
/// ```
/// use wavegraph_fft::{TwiddleTable, num_complex::Complex32};
///
/// static ROOTS: TwiddleTable<f32, 1024> = TwiddleTable::<f32, 1024>::new();
/// assert_eq!(ROOTS.as_slice()[512], Complex32::new(0.0, -1.0));
/// ```
#[derive(Debug)]
pub struct TwiddleTable<T, const HALF: usize>([Complex<T>; HALF]);

impl<T, const HALF: usize> TwiddleTable<T, HALF> {
    /// Returns the forward roots in order of increasing frequency bin.
    #[must_use]
    pub const fn as_slice(&self) -> &[Complex<T>] {
        &self.0
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "the denominator is a power of two and indices up to 2^53 are exact"
)]
const fn first_octant(k: usize, half: usize) -> (f64, f64) {
    // At the diagonal both components must agree exactly because the
    // original and reflected indices coincide.
    if k == half / 4 {
        let diagonal = core::f64::consts::FRAC_1_SQRT_2;
        return (diagonal, diagonal);
    }

    // For x = 2 pi k / N in [0, pi/4], factor consecutive terms of
    // cos(x) and sin(x)/x from highest degree to lowest. At even n
    // their ratios are -x^2 / (n(n-1)) and -x^2 / (n(n+1)).
    // Through degree 16 the first omitted term in either series is
    // bounded by (pi/4)^18 / 18! < 3e-18 before floating-point rounding.
    let x = core::f64::consts::PI * (k as f64 / half as f64);
    let x2 = x * x;
    let mut cos = 1.0;
    let mut sinc = 1.0;
    let mut n = 16.0;
    while n >= 2.0 {
        cos = 1.0 - x2 * cos / (n * (n - 1.0));
        sinc = 1.0 - x2 * sinc / (n * (n + 1.0));
        n -= 2.0;
    }
    (x * sinc, cos)
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "round the final unit-circle coordinates to f32"
)]
const fn round_f32(x: f64) -> f32 {
    x as f32
}

macro_rules! table {
    ($sample:ty, $round:path) => {
        impl<const HALF: usize> TwiddleTable<$sample, HALF> {
            /// Generates forward roots for an FFT of length `2 * HALF`.
            ///
            /// # Panics
            ///
            /// Panics unless `HALF` is a positive power of two and twice
            /// that length fits in `usize`.
            #[must_use]
            #[allow(
                clippy::arithmetic_side_effects,
                reason = "k is in 1..=HALF/4 and all reflected indices are below HALF"
            )]
            pub const fn new() -> Self {
                assert!(HALF.is_power_of_two() && HALF <= usize::MAX / 2);

                // The two-point transform needs only the root at zero.
                // Larger transforms also include a negative quarter turn.
                let mut roots = [Complex::new(1.0, 0.0); HALF];
                let quarter = HALF / 2;
                if quarter > 0 {
                    roots[quarter] = Complex::new(0.0, -1.0);
                }

                // Swap sine and cosine at pi/2 - x. Reflect both angles
                // about pi/2 to obtain pi/2 + x and pi - x, changing
                // only the sign of the real part. Round before reflecting.
                let mut k = 1;
                while k <= HALF / 4 {
                    let (sin, cos) = first_octant(k, HALF);
                    let (s, c) = ($round(sin), $round(cos));
                    roots[k] = Complex::new(c, -s);
                    roots[quarter - k] = Complex::new(s, -c);
                    roots[quarter + k] = Complex::new(-s, -c);
                    roots[HALF - k] = Complex::new(-c, -s);
                    k += 1;
                }
                Self(roots)
            }
        }

        impl<const HALF: usize> Default for TwiddleTable<$sample, HALF> {
            fn default() -> Self {
                Self::new()
            }
        }
    };
}

table!(f32, round_f32);
table!(f64, core::convert::identity);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axes_and_diagonals_are_exact() {
        const TWO: TwiddleTable<f32, 1> = TwiddleTable::<f32, 1>::new();
        assert_eq!(TWO.as_slice(), &[Complex::new(1.0, 0.0)]);

        let eight = TwiddleTable::<f64, 4>::default();
        let d = core::f64::consts::FRAC_1_SQRT_2;
        assert_eq!(eight.as_slice()[1], Complex::new(d, -d));
        assert_eq!(eight.as_slice()[2], Complex::new(0.0, -1.0));
        assert_eq!(eight.as_slice()[3], Complex::new(-d, -d));
    }

    #[test]
    fn static_tables_match_trigonometry() {
        static SINGLE: TwiddleTable<f32, 1024> = TwiddleTable::<f32, 1024>::new();
        static DOUBLE: TwiddleTable<f64, 1024> = TwiddleTable::<f64, 1024>::new();

        for (k, (a, b)) in (0_u16..).zip(SINGLE.as_slice().iter().zip(DOUBLE.as_slice())) {
            let theta = -core::f64::consts::TAU * f64::from(k) / 2048.0;
            let (sin, cos) = num_traits::Float::sin_cos(theta);
            assert!((b.re - cos).abs() < 2e-15 && (b.im - sin).abs() < 2e-15);
            assert!((f64::from(a.re) - cos).abs() < 3e-8);
            assert!((f64::from(a.im) - sin).abs() < 3e-8);
        }
    }

    #[test]
    #[should_panic]
    fn rejects_a_non_power_of_two() {
        let _ = TwiddleTable::<f32, 3>::new();
    }
}
