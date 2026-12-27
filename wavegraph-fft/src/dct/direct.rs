//! Direct sums for short blocks and the less common odd-period transforms.
//!
//! The basis definitions follow [Wang and Hunt (1985)](https://doi.org/10.1016/0096-3003(85)90008-6),
//! section 9, with the endpoint weights and unnormalized scaling of RustDCT.
//! A quarter of one cosine period covers every coefficient, including
//! the sine transforms. Setup uses O(N) space and each block costs O(N^2).

use alloc::boxed::Box;

use super::{
    Dct1, Dct4, Dct5, Dct6, Dct6And7, Dct7, Dct8, DctNum, Dst1, Dst4, Dst5, Dst6, Dst6And7, Dst7,
    Dst8, RequiredScratch, TransformType4, checked_scratch, twiddles::single_twiddle_re,
};
use crate::{Length, TransformError};

pub(super) struct Direct<T, const SHIFT: isize> {
    len: usize,
    cosine: Box<[T]>,
}

impl<T, const SHIFT: isize> Length for Direct<T, SHIFT> {
    fn len(&self) -> usize {
        self.len
    }
}

impl<T, const SHIFT: isize> RequiredScratch for Direct<T, SHIFT> {
    fn get_scratch_len(&self) -> usize {
        self.len
    }
}

impl<T: DctNum, const SHIFT: isize> Direct<T, SHIFT> {
    // Write the angle as pi (j + a/2) (k + b/2) / L. Both half offsets
    // disappear on the integer grid (2j + a)(2k + b) with period 8L.
    // L differs from N by at most one. Store q = 2L steps per quadrant.
    pub(super) fn new(len: usize) -> Result<Self, TransformError> {
        let q = len
            .checked_mul(2)
            .and_then(|n| n.checked_add_signed(SHIFT))
            .ok_or(TransformError::SizeOverflow)?;
        // Leave room for the last phase increment as well as the period.
        if q == 0 || q > usize::MAX / 8 {
            return Err(TransformError::SizeOverflow);
        }
        super::storage::<T>(q.checked_add(1).ok_or(TransformError::SizeOverflow)?)?;
        let period = q << 2;
        let mut cosine: Box<[T]> = (0..=q).map(|i| single_twiddle_re(i, period)).collect();
        // Represent the quarter turn exactly even when cos(pi/2) rounds up.
        cosine[q] = T::zero();
        Ok(Self { len, cosine })
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the validated period leaves room for one extra stride. Weights and products use floating-point samples."
    )]
    fn sum(&self, buffer: &mut [T], scratch: &mut [T], grid: Grid) -> Result<(), TransformError> {
        let input = checked_scratch(self.len, self.len, buffer, scratch)?;
        input.copy_from_slice(buffer);

        // A sample exactly on a reflection boundary contributes once
        // where an interior sample contributes twice. Halve it before
        // applying the same inner product to every output bin.
        let q = self.cosine.len() - 1;
        if grid.a == 0 {
            input[0] = input[0] * T::half();
        }
        if 2 * (self.len - 1) + grid.a == q {
            input[self.len - 1] = input[self.len - 1] * T::half();
        }

        let period = 4 * q;
        for (k, out) in buffer.iter_mut().enumerate() {
            // Moving j by one adds 2(2k + b) grid points. A sine is a
            // cosine delayed by a quarter turn, or advanced by three.
            let row = 2 * k + grid.b;
            let step = 2 * row;
            let mut phase = (grid.a * row
                + if matches!(grid.basis, Basis::Sine) {
                    3 * q
                } else {
                    0
                })
                % period;

            let mut sum = T::zero();
            for &x in input.iter() {
                // Fold the full circle to [0, pi], then reflect about
                // pi/2 with a sign change to index the stored quadrant.
                let i = phase.min(period - phase);
                let weight = if i <= q {
                    self.cosine[i]
                } else {
                    -self.cosine[2 * q - i]
                };
                sum = sum + x * weight;
                phase += step;
                if phase >= period {
                    phase -= period;
                }
            }
            *out = sum;
        }
        Ok(())
    }
}

enum Basis {
    Sine,
    Cosine,
}

struct Grid {
    a: usize,
    b: usize,
    basis: Basis,
}

// Record the period correction 2(L - N) in the plan type. The planner
// cannot accidentally reuse the 2N - 1 table for a 2N + 1 transform.
// The last two columns are the sample and bin offsets in half steps.
macro_rules! direct {
    ($trait:ident, $method:ident, $shift:expr, $basis:ident, $a:literal, $b:literal) => {
        impl<T: DctNum> $trait<T> for Direct<T, $shift> {
            fn $method(&self, buffer: &mut [T], scratch: &mut [T]) -> Result<(), TransformError> {
                self.sum(
                    buffer,
                    scratch,
                    Grid {
                        a: $a,
                        b: $b,
                        basis: Basis::$basis,
                    },
                )
            }
        }
    };
}

direct!(Dct1, process_dct1_with_scratch, -2, Cosine, 0, 0);
direct!(Dst1, process_dst1_with_scratch, 2, Sine, 2, 2);
direct!(Dct4, process_dct4_with_scratch, 0, Cosine, 1, 1);
direct!(Dst4, process_dst4_with_scratch, 0, Sine, 1, 1);
direct!(Dct5, process_dct5_with_scratch, -1, Cosine, 0, 0);
direct!(Dst5, process_dst5_with_scratch, 1, Sine, 2, 2);
direct!(Dct6, process_dct6_with_scratch, -1, Cosine, 1, 0);
direct!(Dct7, process_dct7_with_scratch, -1, Cosine, 0, 1);
direct!(Dst6, process_dst6_with_scratch, 1, Sine, 1, 2);
direct!(Dst7, process_dst7_with_scratch, 1, Sine, 2, 1);
direct!(Dct8, process_dct8_with_scratch, 1, Cosine, 1, 1);
direct!(Dst8, process_dst8_with_scratch, -1, Sine, 1, 1);

impl<T: DctNum> Dct6And7<T> for Direct<T, -1> {}
impl<T: DctNum> Dst6And7<T> for Direct<T, 1> {}
impl<T: DctNum> TransformType4<T> for Direct<T, 0> {}
