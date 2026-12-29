//! A scalar column contains one complex value per row. The same
//! fixed-size kernels handle standalone transforms without an allocator
//! and the columns of the allocating mixed-radix planner.

use super::butterflies::{Butterfly2, Butterfly3, Butterfly4, Butterfly5, Butterfly6, Butterfly7};
use crate::{FftNum, simd::parallel_fft::ParallelFft};
use num_complex::Complex;

macro_rules! column {
    ($plan:ident, $len:literal) => {
        impl<T: FftNum> ParallelFft<Complex<T>, $len> for $plan<T> {
            #[inline(always)]
            fn parallel_fft(&self, mut data: [Complex<T>; $len]) -> [Complex<T>; $len] {
                self.perform_fft_butterfly(&mut data);
                data
            }
        }
    };
}
column!(Butterfly2, 2);
column!(Butterfly3, 3);
column!(Butterfly4, 4);
column!(Butterfly5, 5);
column!(Butterfly6, 6);
column!(Butterfly7, 7);

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::FftDirection;
    use crate::test_utils::check_parallel_fft;

    macro_rules! test_butterfly_func {
        ($test_name:ident, $struct_name:ident, $size:expr) => {
            #[test]
            fn $test_name() {
                let butterfly = $struct_name::new(FftDirection::Forward);
                check_parallel_fft::<Complex<f32>, $size>(&butterfly, FftDirection::Forward);

                let butterfly_inverse = $struct_name::new(FftDirection::Inverse);
                check_parallel_fft::<Complex<f32>, $size>(
                    &butterfly_inverse,
                    FftDirection::Inverse,
                );
            }
        };
    }

    test_butterfly_func!(test_scalar_parallel_butterfly2, Butterfly2, 2);
    test_butterfly_func!(test_scalar_parallel_butterfly3, Butterfly3, 3);
    test_butterfly_func!(test_scalar_parallel_butterfly4, Butterfly4, 4);
    test_butterfly_func!(test_scalar_parallel_butterfly5, Butterfly5, 5);
    test_butterfly_func!(test_scalar_parallel_butterfly6, Butterfly6, 6);
    test_butterfly_func!(test_scalar_parallel_butterfly7, Butterfly7, 7);
}
