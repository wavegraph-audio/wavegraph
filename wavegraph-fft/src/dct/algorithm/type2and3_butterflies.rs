//! Fixed-size type-II and type-III cosine and sine transforms.
//!
//! The kernels specialize [RustDCT's split-radix butterflies] for arrays.
//! Only the entry points take slices. Each checks the block length once
//! before a smaller butterfly can read or write any samples.
//!
//! [RustDCT's split-radix butterflies]: https://github.com/ejmahler/rust_dct/blob/f13431b2adefe172f38f9dbbde51f2e86a0b6f2c/src/algorithm/type2and3_butterflies.rs

#![forbid(unsafe_code)]

use core::marker::PhantomData;

use num_complex::Complex;

use crate::dct::{Dct2, Dct3, DctNum, Dst2, Dst3, RequiredScratch, TransformType2And3, twiddles};
use crate::{Length, TransformError};

// For theta_j = (j + 1/2) pi/N, write the DST-II kernel as
// sin((k+1) theta_j) = (-1)^j cos((N-1-k) theta_j).
// Negating odd samples before a DCT-II and reversing the bins gives the
// DST-II. Transposing reverses those two steps for the DST-III, including
// the half weight that moves from the first to the last input bin.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "floating-point sign changes"
)]
pub(super) fn negate_odd<T: DctNum>(block: &mut [T]) {
    for sample in block.iter_mut().skip(1).step_by(2) {
        *sample = -*sample;
    }
}

macro_rules! butterfly {
    ($name:ident, $len:literal) => {
        impl<T: DctNum> Default for $name<T> {
            fn default() -> Self {
                Self::new()
            }
        }

        impl<T> Length for $name<T> {
            fn len(&self) -> usize {
                $len
            }
        }

        impl<T> RequiredScratch for $name<T> {
            fn get_scratch_len(&self) -> usize {
                0
            }
        }

        impl<T: DctNum> Dct2<T> for $name<T> {
            fn process_dct2_with_scratch(
                &self,
                buffer: &mut [T],
                _: &mut [T],
            ) -> Result<(), TransformError> {
                self.dct2(
                    buffer
                        .try_into()
                        .map_err(|_| TransformError::LengthMismatch)?,
                );
                Ok(())
            }
        }

        impl<T: DctNum> Dct3<T> for $name<T> {
            fn process_dct3_with_scratch(
                &self,
                buffer: &mut [T],
                _: &mut [T],
            ) -> Result<(), TransformError> {
                self.dct3(
                    buffer
                        .try_into()
                        .map_err(|_| TransformError::LengthMismatch)?,
                );
                Ok(())
            }
        }

        impl<T: DctNum> Dst2<T> for $name<T> {
            fn process_dst2_with_scratch(
                &self,
                buffer: &mut [T],
                _: &mut [T],
            ) -> Result<(), TransformError> {
                let block: &mut [T; $len] = buffer
                    .try_into()
                    .map_err(|_| TransformError::LengthMismatch)?;
                negate_odd(block);
                self.dct2(block);
                block.reverse();
                Ok(())
            }
        }

        impl<T: DctNum> Dst3<T> for $name<T> {
            fn process_dst3_with_scratch(
                &self,
                buffer: &mut [T],
                _: &mut [T],
            ) -> Result<(), TransformError> {
                let block: &mut [T; $len] = buffer
                    .try_into()
                    .map_err(|_| TransformError::LengthMismatch)?;
                block.reverse();
                self.dct3(block);
                negate_odd(block);
                Ok(())
            }
        }

        impl<T: DctNum> TransformType2And3<T> for $name<T> {}
    };
}

/// Two-point DCT and DST butterfly for types II and III.
#[derive(Clone, Copy, Debug)]
pub struct Type2And3Butterfly2<T>(PhantomData<T>);

#[allow(
    clippy::arithmetic_side_effects,
    reason = "floating-point sums and scaling"
)]
impl<T: DctNum> Type2And3Butterfly2<T> {
    /// Creates the two-point kernel with no stored coefficients.
    #[must_use]
    pub fn new() -> Self {
        Self(PhantomData)
    }

    #[inline]
    fn dct2(&self, block: &mut [T; 2]) {
        // Bin zero sums the samples. The remaining bin weights them by
        // cos(pi/4) and cos(3 pi/4), opposite signs of 1/sqrt(2).
        let [a, b] = *block;
        *block = [a + b, (a - b) * T::FRAC_1_SQRT_2()];
    }

    #[inline]
    fn dct3(&self, block: &mut [T; 2]) {
        // The transposed kernel takes half the DC bin at both positions.
        let dc = block[0] * T::half();
        let odd = block[1] * T::FRAC_1_SQRT_2();
        *block = [dc + odd, dc - odd];
    }
}

butterfly!(Type2And3Butterfly2, 2);

/// Three-point DCT and DST butterfly for types II and III.
#[derive(Clone, Copy, Debug)]
pub struct Type2And3Butterfly3<T> {
    cos_pi_6: T,
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "floating-point sums and scaling"
)]
impl<T: DctNum> Type2And3Butterfly3<T> {
    /// Precomputes cos(pi/6), the real part of a twelfth root of unity.
    #[must_use]
    pub fn new() -> Self {
        Self {
            cos_pi_6: twiddles::single_twiddle_re(1, 12),
        }
    }

    fn dct2(&self, block: &mut [T; 3]) {
        // The three sample angles are pi/6, pi/2, and 5 pi/6. Bin one
        // cancels the middle sample. Doubling the angles for bin two
        // gives weights (1/2, -1, 1/2) for the same three samples.
        let [a, b, c] = *block;
        let ends = a + c;
        *block = [ends + b, (a - c) * self.cos_pi_6, ends * T::half() - b];
    }

    fn dct3(&self, block: &mut [T; 3]) {
        // Transpose those weights. Both endpoints have equal contributions
        // from bins zero and two, but opposite contributions from bin one.
        let dc = block[0] * T::half();
        let even = dc + block[2] * T::half();
        let odd = block[1] * self.cos_pi_6;
        *block = [even + odd, dc - block[2], even - odd];
    }
}

butterfly!(Type2And3Butterfly3, 3);

// For a pair of differences (a, b) and w = (cos(theta), sin(theta)),
// the odd bins need two projections. Their coefficient matrix equals its
// transpose, so the same operation combines the inverse contributions.
#[inline]
#[allow(clippy::arithmetic_side_effects, reason = "floating-point projections")]
fn project<T: DctNum>(a: T, b: T, w: Complex<T>) -> (T, T) {
    (a * w.re + b * w.im, a * w.im - b * w.re)
}

/// Four-point DCT and DST butterfly for types II and III.
#[derive(Clone, Copy, Debug)]
pub struct Type2And3Butterfly4<T> {
    root: Complex<T>,
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "floating-point sums and differences"
)]
impl<T: DctNum> Type2And3Butterfly4<T> {
    /// Precomputes the cosine and sine at the first sample angle pi/8.
    #[must_use]
    pub fn new() -> Self {
        Self {
            root: twiddles::single_twiddle(1, 16).conj(),
        }
    }

    #[inline]
    fn dct2(&self, block: &mut [T; 4]) {
        // Reflecting an angle about pi/2 preserves even-bin weights and
        // negates odd-bin weights. Pair sums therefore feed a two-point
        // DCT-II, while differences carry both odd bins.
        let [a, b, c, d] = *block;
        let mut even = [a + d, b + c];
        Type2And3Butterfly2::new().dct2(&mut even);

        // cos(3 pi/8) = sin(pi/8), so a single root supplies both weights.
        let (first, third) = project(a - d, b - c, self.root);
        *block = [even[0], first, even[1], third];
    }

    #[inline]
    fn dct3(&self, block: &mut [T; 4]) {
        // Apply the transpose on each branch before undoing the reflection.
        // The two-point DCT-III accounts for the DC half weight.
        let mut even = [block[0], block[2]];
        Type2And3Butterfly2::new().dct3(&mut even);
        let (a, b) = project(block[1], block[3], self.root);
        *block = [even[0] + a, even[1] + b, even[1] - b, even[0] - a];
    }
}

butterfly!(Type2And3Butterfly4, 4);

// Both larger kernels need a half-size DCT and a pair of quarter-size
// transforms. Expand the same split with concrete array lengths so each
// inner call knows its size and has its own fixed local storage.
macro_rules! split_radix {
    ($name:ident, $n:literal, $half:ident, $quarter:ident) => {
        #[doc = concat!($n, "-point split-radix DCT and DST butterfly for types II and III.")]
        #[derive(Clone, Copy, Debug)]
        pub struct $name<T> {
            half: $half<T>,
            quarter: $quarter<T>,
            roots: [Complex<T>; $n / 4],
        }

        #[allow(
            clippy::arithmetic_side_effects,
            reason = "indices stay inside the fixed 8- or 16-point block, and sample arithmetic is floating-point"
        )]
        impl<T: DctNum> $name<T> {
            /// Precomputes the inner butterflies and the first quarter of
            /// the sample angles, theta_j = (2j + 1) pi / (2N).
            #[must_use]
            pub fn new() -> Self {
                Self {
                    half: $half::new(),
                    quarter: $quarter::new(),
                    roots: core::array::from_fn(|j| {
                        twiddles::single_twiddle(2 * j + 1, 4 * $n).conj()
                    }),
                }
            }

            fn dct2(&self, block: &mut [T; $n]) {
                const H: usize = $n / 2;
                const Q: usize = $n / 4;

                // Pair samples j and N-1-j. Their angles add to pi, so
                // the sums carry all even bins. Doubling each angle gives
                // exactly the grid of a half-length DCT-II.
                let mut even = core::array::from_fn(|j| block[j] + block[$n - 1 - j]);
                self.half.dct2(&mut even);

                // The differences a and b at j and H-1-j have angles
                // theta and pi/2 - theta. For k = 4r +/- 1 the odd sum is
                // a cos(k theta) +/- b sin(k theta). Angle addition gives
                // c cos(4r theta) -/+ s sin(4r theta), where (c, s) are
                // the two projections. Now 4 theta lies on the Q-point grid.
                let mut cosine = [T::zero(); Q];
                let mut sine = [T::zero(); Q];
                for (j, &root) in self.roots.iter().enumerate() {
                    let a = block[j] - block[$n - 1 - j];
                    let b = block[H - 1 - j] - block[H + j];
                    (cosine[j], sine[j]) = project(a, b, root);
                }
                self.quarter.dct2(&mut cosine);
                negate_odd(&mut sine);
                self.quarter.dct2(&mut sine);
                sine.reverse();

                // DCT-II starts at r = 0 and DST-II starts at r = 1.
                // Only one term survives at each end of the odd spectrum.
                for (pair, value) in block.chunks_exact_mut(2).zip(even) {
                    pair[0] = value;
                }
                block[1] = cosine[0];
                for r in 1..Q {
                    block[4 * r - 1] = cosine[r] + sine[r - 1];
                    block[4 * r + 1] = cosine[r] - sine[r - 1];
                }
                block[$n - 1] = sine[Q - 1];
            }

            fn dct3(&self, block: &mut [T; $n]) {
                const H: usize = $n / 2;
                const Q: usize = $n / 4;

                // Transpose the even branch. The half-length DCT-III
                // already supplies the desired half weight at bin zero.
                let mut even = core::array::from_fn(|j| block[2 * j]);
                self.half.dct3(&mut even);

                // Transpose the odd-bin sums and differences. Double both
                // unpaired terms to cancel the two type-III half weights
                // at the ends of these inner transforms.
                let mut cosine = [T::zero(); Q];
                let mut sine = [T::zero(); Q];
                cosine[0] = block[1] * T::two();
                for r in 1..Q {
                    let left = block[4 * r - 1];
                    let right = block[4 * r + 1];
                    cosine[r] = left + right;
                    sine[r - 1] = left - right;
                }
                sine[Q - 1] = block[$n - 1] * T::two();
                self.quarter.dct3(&mut cosine);
                sine.reverse();
                self.quarter.dct3(&mut sine);
                negate_odd(&mut sine);

                // The odd contribution changes sign across each reflected
                // pair. Write both members while their even part is live.
                for (j, &root) in self.roots.iter().enumerate() {
                    let (a, b) = project(cosine[j], sine[j], root);
                    block[j] = even[j] + a;
                    block[$n - 1 - j] = even[j] - a;
                    block[H - 1 - j] = even[H - 1 - j] + b;
                    block[H + j] = even[H - 1 - j] - b;
                }
            }
        }

        butterfly!($name, $n);
    };
}

split_radix!(
    Type2And3Butterfly8,
    8,
    Type2And3Butterfly4,
    Type2And3Butterfly2
);
split_radix!(
    Type2And3Butterfly16,
    16,
    Type2And3Butterfly8,
    Type2And3Butterfly4
);
