use alloc::{boxed::Box, sync::Arc};

use num_complex::Complex;
use num_integer::Integer;
use strength_reduce::StrengthReducedUsize;
use transpose;

use crate::array_utils;
use crate::{Direction, Fft, Length};
use crate::{FftDirection, common::FftNum};

// A pair of residues identifies a unique index modulo width * height
// precisely when the two lengths are coprime.
fn check_dimensions(width: usize, height: usize) -> Result<(), crate::TransformError> {
    if width == 0 || height == 0 || width.gcd(&height) != 1 {
        return Err(crate::TransformError::InvalidLength);
    }
    Ok(())
}

/// Implementation of the [Good-Thomas Algorithm (AKA Prime Factor Algorithm)](https://en.wikipedia.org/wiki/Prime-factor_FFT_algorithm)
///
/// This algorithm factors a size n FFT into n1 * n2, where GCD(n1, n2) == 1
///
/// Conceptually, this algorithm is very similar to the Mixed-Radix, except because GCD(n1, n2) == 1 we can do some
/// number theory trickery to reduce the number of floating-point multiplications and additions. Additionally, It can
/// be faster than Mixed-Radix at sizes below 10,000 or so.
///
/// ~~~
/// // Computes a forward FFT of size 1200, using the Good-Thomas Algorithm
/// use wavegraph_fft::algorithm::GoodThomasAlgorithm;
/// use wavegraph_fft::{Fft, FftPlanner};
/// use wavegraph_fft::num_complex::Complex;
/// use wavegraph_fft::num_traits::Zero;
///
/// let mut buffer = vec![Complex{ re: 0.0f32, im: 0.0f32 }; 1200];
///
/// // we need to find an n1 and n2 such that n1 * n2 == 1200 and GCD(n1, n2) == 1
/// // n1 = 48 and n2 = 25 satisfies this
/// let mut planner = FftPlanner::new();
/// let inner_fft_n1 = planner.plan_fft_forward(48).expect("valid transform dimensions");
/// let inner_fft_n2 = planner.plan_fft_forward(25).expect("valid transform dimensions");
///
/// // the good-thomas FFT length will be inner_fft_n1.len() * inner_fft_n2.len() = 1200
/// let fft = GoodThomasAlgorithm::new(inner_fft_n1, inner_fft_n2).expect("valid plan");
/// fft.process(&mut buffer).expect("valid transform dimensions");
/// ~~~
pub struct GoodThomasAlgorithm<T> {
    width: usize,
    width_size_fft: Arc<dyn Fft<T> + Send + Sync>,

    height: usize,
    height_size_fft: Arc<dyn Fft<T> + Send + Sync>,

    reduced_width: StrengthReducedUsize,
    reduced_width_plus_one: StrengthReducedUsize,

    scratch: super::ScratchLengths,

    len: usize,
    direction: FftDirection,
}

impl<T: FftNum> GoodThomasAlgorithm<T> {
    /// Combines two transforms into an FFT of length `width_fft.len() * height_fft.len()`.
    ///
    /// # Errors
    ///
    /// Returns an error if the directions differ, either length is zero,
    /// the lengths are not coprime, or a required buffer length overflows.
    pub fn new(
        mut width_fft: Arc<dyn Fft<T> + Send + Sync>,
        mut height_fft: Arc<dyn Fft<T> + Send + Sync>,
    ) -> Result<Self, crate::TransformError> {
        if width_fft.fft_direction() != height_fft.fft_direction() {
            return Err(crate::TransformError::InvalidDirection);
        }

        let mut width = width_fft.len();
        let mut height = height_fft.len();
        let direction = width_fft.fft_direction();

        check_dimensions(width, height)?;

        // The row permutation below relies on width <= height so that each
        // row wraps at most once as we advance by width + 1.
        if width > height {
            core::mem::swap(&mut width, &mut height);
            core::mem::swap(&mut width_fft, &mut height_fft);
        }

        let len = width
            .checked_mul(height)
            .ok_or(crate::TransformError::SizeOverflow)?;
        crate::plan::check_len::<T>(len)?;

        let scratch =
            super::ScratchLengths::for_passes(len, width_fft.as_ref(), height_fft.as_ref())?;

        Ok(Self {
            width,
            width_size_fft: width_fft,

            height,
            height_size_fft: height_fft,

            reduced_width: StrengthReducedUsize::new(width),
            reduced_width_plus_one: StrengthReducedUsize::new(
                width
                    .checked_add(1)
                    .ok_or(crate::TransformError::SizeOverflow)?,
            ),

            scratch,

            len,
            direction,
        })
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Each row starts inside the slice and the index can overshoot by at most one stride."
    )]
    fn reindex_input(&self, source: &[Complex<T>], destination: &mut [Complex<T>]) {
        // A critical part of the good-thomas algorithm is re-indexing the inputs and outputs.
        // To remap the inputs, we will use the CRT mapping, paired with the normal transpose we'd do for mixed radix.
        //
        // The algorithm for the CRT mapping will work like this:
        // 1: Keep an output index, initialized to 0
        // 2: The output index will be incremented by width + 1
        // 3: At the start of the row, compute if we will increment output_index past self.len()
        //      3a: If we will, then compute exactly how many increments it will take,
        //      3b: Increment however many times as we scan over the input row, copying each element to the output index
        //      3c: Subtract self.len() from output_index
        // 4: Copy each remaining element, then advance destination_index by width + 1.
        // 5: The first index of each row will be the final index of the previous row plus one, but because of our incrementing (width+1) inside the loop, we overshot, so at the end of the row, subtract width from output_index
        //
        // This ends up producing the same result as computing the multiplicative inverse of width mod height and etc by the CRT mapping, but with only one integer division per row, instead of one per element.
        let mut destination_index = 0;
        for mut source_row in source.chunks_exact(self.width) {
            let increments_until_cycle =
                1 + (self.len() - destination_index) / self.reduced_width_plus_one;

            // If we will have to rollover output_index on this row, do it in a separate loop
            if increments_until_cycle < self.width {
                let (pre_cycle_row, post_cycle_row) = source_row.split_at(increments_until_cycle);

                for input_element in pre_cycle_row {
                    destination[destination_index] = *input_element;
                    destination_index += self.reduced_width_plus_one.get();
                }

                // The remaining elements use the same stride after the index wraps.
                source_row = post_cycle_row;
                destination_index -= self.len();
            }

            // Loop over the entire row (if we did not roll over) or what's left of the row (if we did) and keep incrementing output_row
            for input_element in source_row {
                destination[destination_index] = *input_element;
                destination_index += self.reduced_width_plus_one.get();
            }

            // The first index of the next will be the final index this row, plus one.
            // But because of our incrementing (width+1) inside the loop above, we overshot, so subtract width, and we'll get (width + 1) - width = 1
            destination_index -= self.width;
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Row offsets are below the slice length and the final stride adds at most one row."
    )]
    fn reindex_output(&self, source: &[Complex<T>], destination: &mut [Complex<T>]) {
        // A critical part of the good-thomas algorithm is re-indexing the inputs and outputs.
        // To remap the outputs, we will use the ruritanian mapping, paired with the normal transpose we'd do for mixed radix.
        //
        // The algorithm for the ruritanian mapping will work like this:
        // 1: At the start of every row, compute the output index = (y * self.height) % self.width
        // 2: We will increment this output index by self.width for every element
        // 3: Compute where in the row the output index will wrap around
        // 4: Instead of starting copying from the beginning of the row, start copying from after the rollover point
        // 5: When we hit the end of the row, continue from the beginning of the row, continuing to increment the output index by self.width
        //
        // Splitting the row at the wrap point reduces the Ruritanian mapping
        // to one integer division per row.
        for (y, source_chunk) in source.chunks_exact(self.height).enumerate() {
            let (quotient, remainder) =
                StrengthReducedUsize::div_rem(y * self.height, self.reduced_width);

            // Compute our base index and starting point in the row
            let mut destination_index = remainder;
            let start_x = self.height - quotient;

            // Process the first part of the row
            for &sample in &source_chunk[start_x..] {
                destination[destination_index] = sample;
                destination_index += self.width;
            }

            // Wrap back around to the beginning of the row and keep incrementing
            for &sample in &source_chunk[..start_x] {
                destination[destination_index] = sample;
                destination_index += self.width;
            }
        }
    }

    fn perform_fft_inplace(
        &self,
        buffer: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        let (scratch, inner_scratch) = scratch.split_at_mut(self.len());

        // Re-index the input, copying from the buffer to the scratch in the process
        self.reindex_input(buffer, scratch);

        // run FFTs of size `width`
        let width_scratch = if inner_scratch.len() > buffer.len() {
            &mut inner_scratch[..]
        } else {
            &mut buffer[..]
        };
        self.width_size_fft
            .process_with_scratch(scratch, width_scratch)?;

        // transpose
        transpose::transpose(scratch, buffer, self.width, self.height);

        // run FFTs of size 'height'
        self.height_size_fft
            .process_outofplace_with_scratch(buffer, scratch, inner_scratch)?;

        // Re-index the output, copying from the scratch to the buffer in the process
        self.reindex_output(scratch, buffer);
        Ok(())
    }

    fn perform_fft_immut(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        // Re-index the input, copying from the input to the output in the process
        self.reindex_input(input, output);

        // run FFTs of size `width`
        self.width_size_fft.process_with_scratch(output, scratch)?;

        let (scratch, inner_scratch) = scratch.split_at_mut(self.len());

        // transpose
        transpose::transpose(output, scratch, self.width, self.height);

        // run FFTs of size 'height'
        self.height_size_fft
            .process_with_scratch(scratch, inner_scratch)?;

        // Re-index the output, copying from the input to the output in the process
        self.reindex_output(scratch, output);
        Ok(())
    }

    fn perform_fft_out_of_place(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        // Re-index the input, copying from the input to the output in the process
        self.reindex_input(input, output);

        // run FFTs of size `width`
        let width_scratch = if scratch.len() > input.len() {
            &mut scratch[..]
        } else {
            &mut input[..]
        };
        self.width_size_fft
            .process_with_scratch(output, width_scratch)?;

        // transpose
        transpose::transpose(output, input, self.width, self.height);

        // run FFTs of size 'height'
        let height_scratch = if scratch.len() > output.len() {
            &mut scratch[..]
        } else {
            &mut output[..]
        };
        self.height_size_fft
            .process_with_scratch(input, height_scratch)?;

        // Re-index the output, copying from the input to the output in the process
        self.reindex_output(input, output);
        Ok(())
    }
}
boilerplate_fft!(
    GoodThomasAlgorithm,
    |this: &GoodThomasAlgorithm<_>| this.len,
    |this: &GoodThomasAlgorithm<_>| this.scratch.inplace,
    |this: &GoodThomasAlgorithm<_>| this.scratch.outofplace,
    |this: &GoodThomasAlgorithm<_>| this.scratch.immutable
);

/// Implementation of the Good-Thomas Algorithm, specialized for smaller input sizes
///
/// This algorithm factors a size n FFT into n1 * n2, where GCD(n1, n2) == 1
///
/// Conceptually, this algorithm is very similar to MixedRadix, except because GCD(n1, n2) == 1 we can do some
/// number theory trickery to reduce the number of floating point operations. It typically performs
/// better than MixedRadixSmall, especially at the smallest sizes.
///
/// ~~~
/// // Computes a forward FFT of size 56 using GoodThomasAlgorithmSmall
/// use std::sync::Arc;
/// use wavegraph_fft::algorithm::GoodThomasAlgorithmSmall;
/// use wavegraph_fft::algorithm::butterflies::{Butterfly7, Butterfly8};
/// use wavegraph_fft::{Fft, FftDirection};
/// use wavegraph_fft::num_complex::Complex;
///
/// let mut buffer = vec![Complex{ re: 0.0f32, im: 0.0f32 }; 56];
///
/// // we need to find an n1 and n2 such that n1 * n2 == 56 and GCD(n1, n2) == 1
/// // n1 = 7 and n2 = 8 satisfies this
/// let inner_fft_n1 = Arc::new(Butterfly7::new(FftDirection::Forward));
/// let inner_fft_n2 = Arc::new(Butterfly8::new(FftDirection::Forward));
///
/// // the good-thomas FFT length will be inner_fft_n1.len() * inner_fft_n2.len() = 56
/// let fft = GoodThomasAlgorithmSmall::new(inner_fft_n1, inner_fft_n2).expect("valid plan");
/// fft.process(&mut buffer).expect("valid transform dimensions");
/// ~~~
pub struct GoodThomasAlgorithmSmall<T> {
    width: usize,
    width_size_fft: Arc<dyn Fft<T> + Send + Sync>,

    height: usize,
    height_size_fft: Arc<dyn Fft<T> + Send + Sync>,

    input_output_map: Box<[usize]>,

    direction: FftDirection,
}

impl<T: FftNum> GoodThomasAlgorithmSmall<T> {
    /// Combines two transforms into an FFT of length `width_fft.len() * height_fft.len()`.
    ///
    /// # Errors
    ///
    /// Returns an error if the directions differ, either length is zero,
    /// the lengths are not coprime, or a required table length overflows.
    /// Each inner FFT must also use no out-of-place scratch and at most
    /// its own length in scratch elements for in-place transforms.
    pub fn new(
        width_fft: Arc<dyn Fft<T> + Send + Sync>,
        height_fft: Arc<dyn Fft<T> + Send + Sync>,
    ) -> Result<Self, crate::TransformError> {
        if width_fft.fft_direction() != height_fft.fft_direction() {
            return Err(crate::TransformError::InvalidDirection);
        }

        let width = width_fft.len();
        let height = height_fft.len();
        let len = width
            .checked_mul(height)
            .ok_or(crate::TransformError::SizeOverflow)?;
        crate::plan::check_len::<T>(len)?;
        check_dimensions(width, height)?;

        for plan in [&width_fft, &height_fft] {
            if plan.get_outofplace_scratch_len() != 0 || plan.get_inplace_scratch_len() > plan.len()
            {
                return Err(crate::TransformError::InsufficientScratch);
            }
        }

        let input_output_map = Self::index_maps(width, height, len);

        Ok(Self {
            direction: width_fft.fft_direction(),

            width,
            width_size_fft: width_fft,

            height,
            height_size_fft: height_fft,

            input_output_map,
        })
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Both dimensions are positive. Each product is below len and the sum fits the checked 2 * len."
    )]
    fn index_maps(width: usize, height: usize, len: usize) -> Box<[usize]> {
        let map_len = len
            .checked_mul(2)
            .expect("Good-Thomas index table overflow");
        let mut maps = vec![0; map_len];
        let (input_map, output_map) = maps.split_at_mut(len);

        // For N = width * height, sample n = x * height + y * width
        // contributes n * k / N = x * k / width + y * k / height
        // turns to bin k. Reducing n modulo N preserves that phase.
        // Store x contiguously so the width transform runs first.
        for (i, sample) in input_map.iter_mut().enumerate() {
            let (x, y) = (i % width, i / width);
            *sample = (x * height + y * width) % len;
        }

        // The two transforms therefore give bin k at x = k mod width
        // and y = k mod height. After the transpose, y is contiguous.
        // Coprimality makes this a bijection by the Chinese remainder
        // theorem, so visiting each k fills every slot exactly once.
        for k in 0..len {
            let (x, y) = (k % width, k % height);
            output_map[x * height + y] = k;
        }
        maps.into_boxed_slice()
    }

    fn perform_fft_immut(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        // These asserts are for the unsafe blocks down below. we're relying on the optimizer to get rid of this assert
        assert_eq!(self.len(), input.len());
        assert_eq!(self.len(), output.len());

        let (input_map, output_map) = self.input_output_map.split_at(self.len());

        // copy the input using our reordering mapping
        for (output_element, &input_index) in output.iter_mut().zip(input_map.iter()) {
            *output_element = input[input_index];
        }

        // run FFTs of size `width`
        self.width_size_fft.process_with_scratch(output, scratch)?;

        // transpose
        unsafe { array_utils::transpose_small(self.width, self.height, output, scratch) };

        // run FFTs of size 'height'
        self.height_size_fft.process_with_scratch(scratch, output)?;

        // copy to the output, using our output permutation
        for (input_element, &output_index) in scratch.iter().zip(output_map.iter()) {
            output[output_index] = *input_element;
        }
        Ok(())
    }

    fn perform_fft_out_of_place(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        _scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        // These asserts are for the unsafe blocks down below. we're relying on the optimizer to get rid of this assert
        assert_eq!(self.len(), input.len());
        assert_eq!(self.len(), output.len());

        let (input_map, output_map) = self.input_output_map.split_at(self.len());

        // copy the input using our reordering mapping
        for (output_element, &input_index) in output.iter_mut().zip(input_map.iter()) {
            *output_element = input[input_index];
        }

        // run FFTs of size `width`
        self.width_size_fft.process_with_scratch(output, input)?;

        // transpose
        unsafe { array_utils::transpose_small(self.width, self.height, output, input) };

        // run FFTs of size 'height'
        self.height_size_fft.process_with_scratch(input, output)?;

        // copy to the output, using our output permutation
        for (input_element, &output_index) in input.iter().zip(output_map.iter()) {
            output[output_index] = *input_element;
        }
        Ok(())
    }

    fn perform_fft_inplace(
        &self,
        buffer: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        // These asserts are for the unsafe blocks down below. we're relying on the optimizer to get rid of this assert
        assert_eq!(self.len(), buffer.len());
        assert_eq!(self.len(), scratch.len());

        let (input_map, output_map) = self.input_output_map.split_at(self.len());

        // copy the input using our reordering mapping
        for (output_element, &input_index) in scratch.iter_mut().zip(input_map.iter()) {
            *output_element = buffer[input_index];
        }

        // run FFTs of size `width`
        self.width_size_fft.process_with_scratch(scratch, buffer)?;

        // transpose
        unsafe { array_utils::transpose_small(self.width, self.height, scratch, buffer) };

        // run FFTs of size 'height'
        self.height_size_fft
            .process_outofplace_with_scratch(buffer, scratch, &mut [])?;

        // copy to the output, using our output permutation
        for (input_element, &output_index) in scratch.iter().zip(output_map.iter()) {
            buffer[output_index] = *input_element;
        }
        Ok(())
    }
}
boilerplate_fft!(
    GoodThomasAlgorithmSmall,
    |this: &GoodThomasAlgorithmSmall<_>| this.input_output_map.len() / 2,
    |this: &GoodThomasAlgorithmSmall<_>| this.len(),
    |_| 0,
    |this: &GoodThomasAlgorithmSmall<_>| this.len()
);

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::test_utils::check_fft_algorithm;
    use crate::{algorithm::Dft, test_utils::BigScratchAlgorithm};
    use alloc::sync::Arc;
    use alloc::vec::Vec;
    use num_integer::gcd;
    use num_traits::Zero;

    #[test]
    fn test_good_thomas() {
        for width in 1..12 {
            for height in 1..12 {
                if gcd(width, height) == 1 {
                    test_good_thomas_with_lengths(width, height, FftDirection::Forward);
                    test_good_thomas_with_lengths(width, height, FftDirection::Inverse);
                }
            }
        }
    }

    #[test]
    fn test_good_thomas_small() {
        let butterfly_sizes = [1, 2, 3, 4, 5, 6, 7, 8, 16];
        for width in &butterfly_sizes {
            for height in &butterfly_sizes {
                if gcd(*width, *height) == 1 {
                    test_good_thomas_small_with_lengths(*width, *height, FftDirection::Forward);
                    test_good_thomas_small_with_lengths(*width, *height, FftDirection::Inverse);
                }
            }
        }
    }

    fn test_good_thomas_with_lengths(width: usize, height: usize, direction: FftDirection) {
        let width_fft: Arc<dyn Fft<f32> + Send + Sync> =
            Arc::new(Dft::new(width, direction).expect("valid transform"));
        let height_fft: Arc<dyn Fft<f32> + Send + Sync> =
            Arc::new(Dft::new(height, direction).expect("valid transform"));

        let fft = GoodThomasAlgorithm::new(width_fft, height_fft).expect("valid transform");

        check_fft_algorithm(
            &fft,
            width.checked_mul(height).expect("small test FFT"),
            direction,
        );
    }

    fn test_good_thomas_small_with_lengths(width: usize, height: usize, direction: FftDirection) {
        let width_fft: Arc<dyn Fft<f32> + Send + Sync> =
            Arc::new(Dft::new(width, direction).expect("valid transform"));
        let height_fft: Arc<dyn Fft<f32> + Send + Sync> =
            Arc::new(Dft::new(height, direction).expect("valid transform"));

        let fft = GoodThomasAlgorithmSmall::new(width_fft, height_fft).expect("valid transform");

        check_fft_algorithm(
            &fft,
            width.checked_mul(height).expect("small test FFT"),
            direction,
        );
    }

    #[test]
    fn test_good_thomas_small_rejects_inner_len_product_overflow() {
        // Regression test for a memory safety issue: GoodThomasAlgorithmSmall
        // accepts safe user-provided Fft trait objects, so adversarial coprime
        // `len()` values must be rejected before a wrapped length can validate a
        // tiny buffer and then reach unsafe transpose_small with the original huge
        // dimensions.
        let width_fft: Arc<dyn Fft<f32> + Send + Sync> = Arc::new(BigScratchAlgorithm {
            len: usize::MAX,
            inplace_scratch: 0,
            outofplace_scratch: 0,
            immut_scratch: 0,
            direction: FftDirection::Forward,
        });
        let height_fft: Arc<dyn Fft<f32> + Send + Sync> = Arc::new(BigScratchAlgorithm {
            len: usize::MAX - 2,
            inplace_scratch: 0,
            outofplace_scratch: 0,
            immut_scratch: 0,
            direction: FftDirection::Forward,
        });

        assert!(matches!(
            GoodThomasAlgorithmSmall::new(width_fft, height_fft),
            Err(crate::TransformError::SizeOverflow)
        ));
    }

    #[test]
    fn test_output_mapping() {
        let width = 15;
        for height in 3..width {
            if gcd(width, height) == 1 {
                let width_fft: Arc<dyn Fft<f32> + Send + Sync> =
                    Arc::new(Dft::new(width, FftDirection::Forward).expect("valid transform"));
                let height_fft: Arc<dyn Fft<f32> + Send + Sync> =
                    Arc::new(Dft::new(height, FftDirection::Forward).expect("valid transform"));

                let fft = GoodThomasAlgorithm::new(width_fft, height_fft).expect("valid transform");

                let mut buffer = vec![Complex { re: 0.0, im: 0.0 }; fft.len()];

                fft.process(&mut buffer)
                    .expect("valid transform dimensions");
            }
        }
    }

    // Verify that the Good-Thomas algorithm correctly provides scratch space to inner FFTs
    #[test]
    fn test_good_thomas_inner_scratch() {
        let scratch_lengths = [1, 5, 24];

        let mut inner_ffts: Vec<Arc<dyn Fft<f32> + Send + Sync>> = Vec::new();

        for &len in &scratch_lengths {
            for &inplace_scratch in &scratch_lengths {
                for &outofplace_scratch in &scratch_lengths {
                    for &immut_scratch in &scratch_lengths {
                        inner_ffts.push(Arc::new(BigScratchAlgorithm {
                            len,
                            inplace_scratch,
                            outofplace_scratch,
                            immut_scratch,
                            direction: FftDirection::Forward,
                        }));
                    }
                }
            }
        }

        for width_fft in inner_ffts.iter() {
            for height_fft in inner_ffts.iter() {
                if width_fft.len() == height_fft.len() {
                    continue;
                }

                let fft = GoodThomasAlgorithm::new(Arc::clone(width_fft), Arc::clone(height_fft))
                    .expect("valid transform");

                let mut inplace_buffer = vec![Complex::zero(); fft.len()];
                let mut inplace_scratch = vec![Complex::zero(); fft.get_inplace_scratch_len()];

                fft.process_with_scratch(&mut inplace_buffer, &mut inplace_scratch)
                    .expect("valid transform dimensions");

                let mut outofplace_input = vec![Complex::zero(); fft.len()];
                let mut outofplace_output = vec![Complex::zero(); fft.len()];
                let mut outofplace_scratch =
                    vec![Complex::zero(); fft.get_outofplace_scratch_len()];

                fft.process_outofplace_with_scratch(
                    &mut outofplace_input,
                    &mut outofplace_output,
                    &mut outofplace_scratch,
                )
                .expect("valid transform");

                let immut_input = vec![Complex::zero(); fft.len()];
                let mut immut_output = vec![Complex::zero(); fft.len()];
                let mut immut_scratch = vec![Complex::zero(); fft.get_immutable_scratch_len()];

                fft.process_immutable_with_scratch(
                    &immut_input,
                    &mut immut_output,
                    &mut immut_scratch,
                )
                .expect("valid transform");
            }
        }
    }
}
