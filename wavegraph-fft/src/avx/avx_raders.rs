use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::{any::TypeId, arch::x86_64::*};

use num_complex::Complex;
use num_integer::Integer;
use num_traits::Zero;
use strength_reduce::StrengthReducedUsize;

use crate::{Direction, Fft, FftNum, Length};
use crate::{FftDirection, array_utils};
use crate::{math_utils, twiddles};

use super::avx_vector;
use super::{
    AvxNum,
    avx_vector::{AvxArray, AvxArrayMut, AvxVector, AvxVector128, AvxVector256},
};

// This struct wraps the necessary data to compute (a * b) % divisor, where b and divisor are determined at runtime but rarely change, and a changes on every call.
// It's written using AVX2 instructions and assumes the input a are 64-bit integers, and has a restriction that each a, b, and divisor must be 31-bit numbers or smaller.
#[derive(Clone)]
struct VectorizedMultiplyMod {
    b: __m256i,
    divisor: __m256i,
    intermediate: __m256i,
}

impl VectorizedMultiplyMod {
    #[target_feature(enable = "avx")]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The divisor is positive and the reduced multiplier fits 31 bits before the 32-bit shift."
    )]
    unsafe fn new(b: u32, divisor: u32) -> Self {
        assert!(
            (1..1_u32 << 31).contains(&divisor),
            "Rader's divisor must be in 1..2^31"
        );

        let b = b % divisor;
        let intermediate = (i64::from(b) << 32) / i64::from(divisor);

        Self {
            b: _mm256_set1_epi64x(i64::from(b)),
            divisor: _mm256_set1_epi64x(i64::from(divisor)),
            intermediate: _mm256_set1_epi64x(intermediate),
        }
    }

    // Input: 4 unsigned 64-bit numbers, each less than 2^31
    // Output: (x * multiplier) % divisor for each x in input
    #[allow(unused)]
    #[inline(always)]
    unsafe fn mul_rem(&self, a: __m256i) -> __m256i {
        unsafe {
            // Pretty hacky, but we need to prove to the compiler that each entry of the divisor is a 32-bit number, by blending the divisor vector with zeroes in the upper bits of each number.
            // If we don't do this manually, the compiler will do it anyways, but only for _mm256_mul_epu32, not for the _mm256_sub_epi64 correction step at the end
            // That inconsistency costs an extra register and additional instructions for a 64-bit divisor.
            // Since we know that can't happen, we can placate the compiler by explicitly zeroing the upper 32 bit of each divisor and relying on the compiler to lift it out of the loop.
            let masked_divisor = _mm256_blend_epi32(self.divisor, _mm256_setzero_si256(), 0xAA);

            // compute the integer quotient of (a * b) / divisor. Our precomputed intermediate value lets us skip the expensive division via arithmetic strength reduction
            let quotient = _mm256_srli_epi64(_mm256_mul_epu32(a, self.intermediate), 32);

            // Now we can compute numerator - quotient * divisor to get the remainder
            let numerator = _mm256_mul_epu32(a, self.b);
            let quotient_product = _mm256_mul_epu32(quotient, masked_divisor);

            // Standard remainder formula: remainder = numerator - quotient * divisor
            let remainder = _mm256_sub_epi64(numerator, quotient_product);

            // it's possible for the "remainder" to end up between divisor and 2 * divisor. so we'll subtract divisor from remainder, which will make some of the result negative
            // We can then use the subtracted result as the input to a blendv. Sadly avx doesn't have a blendv_epi32 or blendv_epi64, so we're gonna do blendv_pd instead
            // this works because blendv looks at the uppermost bit to decide which variable to use, and for a two's complement i64, the upper most bit is 1 when the number is negative!
            // So when the subtraction result is negative, the uppermost bit is 1, which means the blend will choose the second param, which is the unsubtracted remainder
            let casted_remainder = _mm256_castsi256_pd(remainder);
            let subtracted_remainder =
                _mm256_castsi256_pd(_mm256_sub_epi64(remainder, masked_divisor));

            _mm256_castpd_si256(_mm256_blendv_pd(
                subtracted_remainder,
                casted_remainder,
                subtracted_remainder,
            ))
        }
    }
}

/// Implementation of Rader's Algorithm, using AVX2 instructions.
///
/// This algorithm computes a prime-sized FFT in O(nlogn) time. It does this by converting this size n FFT into a
/// size (n - 1), which is composite for primes greater than 3.
///
/// The worst case for this algorithm is when (n - 1) is 2 * prime, resulting in a
/// [Cunningham Chain](https://en.wikipedia.org/wiki/Cunningham_chain)
///
/// Rader's Algorithm is relatively expensive compared to other FFT algorithms. Benchmarking shows that it is up to
/// an order of magnitude slower than similar composite sizes.
pub struct RadersAvx2<A: AvxNum, T> {
    input_index_multiplier: VectorizedMultiplyMod,
    input_index_init: __m256i,

    output_index_mapping: Box<[__m128i]>,
    twiddles: Box<[A::VectorType]>,

    inner_fft: Arc<dyn Fft<T> + Send + Sync>,

    len: usize,

    inplace_scratch_len: usize,
    outofplace_scratch_len: usize,
    immut_scratch_len: usize,
    direction: FftDirection,

    _phantom: core::marker::PhantomData<T>,
}

impl<A: AvxNum, T: FftNum> RadersAvx2<A, T> {
    /// Preallocates necessary arrays and precomputes necessary data to efficiently compute the FFT
    /// Returns `Err(())` if AVX, FMA, or AVX2 is unavailable or if the
    /// output indices exceed the signed AVX2 gather range.
    ///
    /// # Panics
    /// Panics if the supported length (inner FFT length plus one) is not an odd prime.
    #[inline]
    pub fn new(inner_fft: Arc<dyn Fft<T> + Send + Sync>) -> Result<Self, ()> {
        // Internal sanity check: Make sure that A == T.
        // This struct has two generic parameters A and T, but they must always be the same, and are only kept separate to help work around the lack of specialization.
        // It would be cool if we could do this as a static_assert instead
        let id_a = TypeId::of::<A>();
        let id_t = TypeId::of::<T>();
        assert_eq!(id_a, id_t);

        // The largest complex index is the inner FFT length. For f32
        // each gather index selects one complex pair.
        // For f64 it reads lanes 2*i and 2*i + 1, leaving 30 bits for i.
        let inner_fft_len = inner_fft.len();
        let index_limit = if A::VectorType::COMPLEX_PER_VECTOR == 4 {
            1_usize << 31
        } else {
            1_usize << 30
        };
        if crate::cpu::avx_fma() && crate::cpu::avx2() && inner_fft_len < index_limit {
            // SAFETY: AVX is available and all output gather indices fit i32.
            Ok(unsafe { Self::new_with_avx(inner_fft, inner_fft_len) })
        } else {
            Err(())
        }
    }

    #[target_feature(enable = "avx")]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Products of two 31-bit indices fit x86_64 usize. Twiddle scaling and conjugation use floating point."
    )]
    unsafe fn new_with_avx(inner_fft: Arc<dyn Fft<T> + Send + Sync>, inner_fft_len: usize) -> Self {
        unsafe {
            // The gather bound keeps products of indices within 62 bits.
            let len = inner_fft_len
                .checked_add(1)
                .expect("Rader's length must fit usize");
            let modulus = u32::try_from(len).expect("Rader's length must fit u32");
            assert!(
                len > 2 && math_utils::is_prime(len),
                "Rader's AVX2 algorithm requires an odd prime length, got {len}"
            );

            let direction = inner_fft.fft_direction();
            let reduced_len = StrengthReducedUsize::new(len);

            // For a primitive root g, extended GCD gives g*x + len*y = 1.
            // Reducing x modulo len gives the inverse of g in 0..len.
            let root = math_utils::primitive_root(u64::from(modulus))
                .expect("An odd prime has a primitive root");
            let root_signed = i64::try_from(root).expect("The root is below the 31-bit modulus");
            let gcd_data = i64::extended_gcd(&root_signed, &i64::from(modulus));
            let primitive_root_inverse = usize::try_from(gcd_data.x.rem_euclid(i64::from(modulus)))
                .expect("The reduced inverse fits a gather index");
            let primitive_root = usize::try_from(root).expect("The root fits a gather index");

            // precompute the coefficients to use inside the process method
            let inner_fft_scale = T::one()
                / T::from_usize(inner_fft_len)
                    .expect("Inner FFT length fits the floating-point type");
            let mut inner_fft_input = vec![Complex::zero(); inner_fft_len];
            let mut twiddle_input = 1;
            for input_cell in &mut inner_fft_input {
                let twiddle = twiddles::compute_twiddle(twiddle_input, len, direction);
                *input_cell = twiddle * inner_fft_scale;

                twiddle_input = (twiddle_input * primitive_root_inverse) % reduced_len;
            }

            let required_inner_scratch = inner_fft.get_inplace_scratch_len();
            let extra_inner_scratch = if required_inner_scratch <= inner_fft_len {
                0
            } else {
                required_inner_scratch
            };

            //precompute a FFT of our reordered twiddle factors
            let mut inner_fft_scratch = vec![Zero::zero(); required_inner_scratch];
            inner_fft
                .process_with_scratch(&mut inner_fft_input, &mut inner_fft_scratch)
                .expect("internal AVX plan and exact scratch");

            // When computing the FFT, we'll want this array to be pre-conjugated, so conjugate it. at the same time, convert it to vectors for convenient use later.
            let conjugation_mask =
                AvxVector256::broadcast_complex_elements(Complex::new(A::zero(), -A::zero()));

            let inner_fft_multiplier: Box<[_]> = {
                // Specialization workaround: See the comments in FftPlannerAvx::new() for why these calls to array_utils::workaround_transmute are necessary
                let transmuted_inner_input: &mut [Complex<A>] =
                    array_utils::workaround_transmute_mut(&mut inner_fft_input);

                transmuted_inner_input
                    .chunks(A::VectorType::COMPLEX_PER_VECTOR)
                    .map(|chunk| {
                        let chunk_vector = match chunk.len() {
                            1 => chunk.load_partial1_complex(0).zero_extend(),
                            2 => {
                                if chunk.len() == A::VectorType::COMPLEX_PER_VECTOR {
                                    chunk.load_complex(0)
                                } else {
                                    chunk.load_partial2_complex(0).zero_extend()
                                }
                            }
                            3 => chunk.load_partial3_complex(0),
                            4 => chunk.load_complex(0),
                            _ => unreachable!(),
                        };
                        AvxVector::xor(chunk_vector, conjugation_mask) // compute our conjugation by xoring our data with a precomputed mask
                    })
                    .collect()
            };

            // Set up the data for our input index remapping computation
            const NUM_POWERS: usize = 5;
            let mut root_powers = [0; NUM_POWERS];
            let mut current_power = 1;
            for power in &mut root_powers {
                *power = current_power;
                current_power = (current_power * primitive_root) % reduced_len;
            }

            let (input_index_multiplier, input_index_init) =
                if A::VectorType::COMPLEX_PER_VECTOR == 4 {
                    (
                        VectorizedMultiplyMod::new(
                            u32::try_from(root_powers[4])
                                .expect("Powers are reduced modulo the 31-bit prime"),
                            modulus,
                        ),
                        _mm256_loadu_si256(root_powers.as_ptr().add(1) as *const __m256i),
                    )
                } else {
                    let duplicated_powers = [
                        root_powers[1],
                        root_powers[1],
                        root_powers[2],
                        root_powers[2],
                    ];
                    (
                        VectorizedMultiplyMod::new(
                            u32::try_from(root_powers[2])
                                .expect("Powers are reduced modulo the 31-bit prime"),
                            modulus,
                        ),
                        _mm256_loadu_si256(duplicated_powers.as_ptr() as *const __m256i),
                    )
                };

            // Set up our output index remapping. Ideally we could compute the output indexes on the fly, but the output reindexing requires scatter, which doesn't exist until avx-512
            // Instead, we can invert the scatter indexes to be gather indexes. But if there's an algorithmic way to compute this, I don't know what it is --
            // so we won't be able to compute it on the fly with some sort of VectorizedMultiplyMod thing. Instead, we're going to precompute the inverted mapping and gather from that mapping.
            // We want enough elements in our array to fill out an entire set of vectors so that we don't have to deal with any partial indexes etc.
            let mapping_size = 1 + len.next_multiple_of(A::VectorType::COMPLEX_PER_VECTOR);
            let mut output_mapping_inverse: Vec<i32> = vec![0; mapping_size];
            let mut output_index = 1;
            for i in 1..len {
                output_index = (output_index * primitive_root_inverse) % reduced_len;
                output_mapping_inverse[output_index] =
                    i32::try_from(i).expect("Gather indices are below 2^31");
            }

            // the actual vector of indexes depends on whether we're f32 or f64
            let output_index_mapping = if A::VectorType::COMPLEX_PER_VECTOR == 4 {
                output_mapping_inverse[1..]
                    .chunks_exact(A::VectorType::COMPLEX_PER_VECTOR)
                    .map(|chunk| _mm_loadu_si128(chunk.as_ptr() as *const __m128i))
                    .collect::<Box<[__m128i]>>()
            } else {
                output_mapping_inverse[1..]
                    .chunks_exact(A::VectorType::COMPLEX_PER_VECTOR)
                    .map(|chunk| {
                        let duplicated_indexes = [chunk[0], chunk[0], chunk[1], chunk[1]];
                        _mm_loadu_si128(duplicated_indexes.as_ptr() as *const __m128i)
                    })
                    .collect::<Box<[__m128i]>>()
            };
            let inplace_scratch_len = len
                .checked_add(extra_inner_scratch)
                .expect("Rader's in-place scratch length must fit usize");
            let immut_scratch_len = len
                .checked_add(required_inner_scratch)
                .expect("Rader's immutable scratch length must fit usize");
            Self {
                input_index_multiplier,
                input_index_init,

                output_index_mapping,

                inner_fft,
                twiddles: inner_fft_multiplier,

                len,

                inplace_scratch_len,
                outofplace_scratch_len: extra_inner_scratch,
                immut_scratch_len,
                direction,

                _phantom: core::marker::PhantomData,
            }
        }
    }

    // Reorder the nonzero input indices by successive powers of the primitive root.
    #[target_feature(enable = "avx2", enable = "avx", enable = "fma")]
    unsafe fn prepare_raders(&self, input: &[Complex<A>], output: &mut [Complex<A>]) {
        unsafe {
            let mut indexes = self.input_index_init;

            let index_multiplier = self.input_index_multiplier.clone();

            // Gather the input pairs in permutation order, one output vector at a time.
            let mut chunks_iter = output[1..].chunks_exact_mut(A::VectorType::COMPLEX_PER_VECTOR);
            for mut chunk in chunks_iter.by_ref() {
                let gathered_elements =
                    A::VectorType::gather_complex_avx2_index64(input.as_ptr(), indexes);

                // advance our indexes
                indexes = index_multiplier.mul_rem(indexes);

                // Store this chunk
                chunk.store_complex(gathered_elements, 0);
            }

            // at this point, we either have 0 or 2 remaining elements to gather. because we know our length ends in 1 or 3. so when we subtract 1 for the inner FFT, that gives us 0 or 2
            let mut output_remainder = chunks_iter.into_remainder();
            if output_remainder.len() == 2 {
                let half_data = AvxVector128::gather64_complex_avx2(
                    input.as_ptr(),
                    _mm256_castsi256_si128(indexes),
                );

                // store the remainder in the last chunk
                output_remainder.store_partial2_complex(half_data, 0);
            }
        }
    }

    // Do the necessary finalization for rader's algorithm: Reorder the inputs into the output buffer, conjugating the input as we go, and add the first input value to every output value
    #[target_feature(enable = "avx2", enable = "avx", enable = "fma")]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Negating floating-point zero produces the sign mask. A nonempty remainder has a final index vector."
    )]
    unsafe fn finalize_raders(&self, input: &[Complex<A>], output: &mut [Complex<A>]) {
        unsafe {
            // We need to conjugate elements as a part of the finalization step, and sadly we can't roll it into any other instructions. So we'll do it via an xor.
            let conjugation_mask =
                AvxVector256::broadcast_complex_elements(Complex::new(A::zero(), -A::zero()));

            let mut chunks_iter = output[1..].chunks_exact_mut(A::VectorType::COMPLEX_PER_VECTOR);
            for (i, mut chunk) in chunks_iter.by_ref().enumerate() {
                let index_chunk = *self.output_index_mapping.get_unchecked(i);
                let gathered_elements =
                    A::VectorType::gather_complex_avx2_index32(input.as_ptr(), index_chunk);

                let conjugated_elements = AvxVector::xor(gathered_elements, conjugation_mask);
                chunk.store_complex(conjugated_elements, 0);
            }

            // at this point, we either have 0 or 2 remaining elements to gather. because we know our length ends in 1 or 3. so when we subtract 1 for the inner FFT, that gives us 0 or 2
            let mut output_remainder = chunks_iter.into_remainder();
            if output_remainder.len() == 2 {
                let index_chunk = *self
                    .output_index_mapping
                    .get_unchecked(self.output_index_mapping.len() - 1);
                let half_data = AvxVector128::gather32_complex_avx2(input.as_ptr(), index_chunk);

                let conjugated_elements = AvxVector::xor(half_data, conjugation_mask.lo());
                output_remainder.store_partial2_complex(conjugated_elements, 0);
            }
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Adding the first sample to the DC term uses complex floating-point arithmetic."
    )]
    fn perform_fft_immut(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        unsafe {
            // Specialization workaround: See the comments in FftPlannerAvx::new() for why these calls to array_utils::workaround_transmute are necessary
            let transmuted_input: &[Complex<A>] = array_utils::workaround_transmute(input);
            let transmuted_output: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(output);
            self.prepare_raders(transmuted_input, transmuted_output)
        }

        let first_input = &input[0];
        let (first_output, inner_output) = output
            .split_first_mut()
            .expect("Rader's FFT has a nonempty output");
        let (scratch2, extra_scratch) = scratch.split_at_mut(self.len());
        let scratch = &mut scratch2[1..];

        // Both inner transforms need the advertised workspace. The
        // len - 1 elements in scratch hold the convolution between them
        // and can be too short for the inner plan's own scratch space.
        self.inner_fft
            .process_with_scratch(inner_output, extra_scratch)?;

        // inner_output[0] now contains the sum of elements 1..n. we want the sum of all inputs, so all we need to do is add the first input
        *first_output = inner_output[0] + *first_input;

        // multiply the inner result with our cached setup data
        // also conjugate every entry. this sets us up to do an inverse FFT
        // (because an inverse FFT is equivalent to a normal FFT where you conjugate both the inputs and outputs)
        unsafe {
            // Specialization workaround: See the comments in FftPlannerAvx::new() for why these calls to array_utils::workaround_transmute are necessary
            let transmuted_inner_input: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(scratch);
            let transmuted_inner_output: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(inner_output);
            avx_vector::pairwise_complex_mul_conjugated(
                transmuted_inner_output,
                transmuted_inner_input,
                &self.twiddles,
            )
        };

        // We need to add the first input value to all output values. We can accomplish this by adding it to the DC input of our inner ifft.
        // Of course, we have to conjugate it, just like we conjugated the complex multiplied above
        scratch[0] = scratch[0] + first_input.conj();

        self.inner_fft
            .process_with_scratch(scratch, extra_scratch)?;
        scratch2[0] = *first_input;

        // copy the final values into the output, reordering as we go
        unsafe {
            // Specialization workaround: See the comments in FftPlannerAvx::new() for why these calls to array_utils::workaround_transmute are necessary
            let transmuted_input: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(scratch2);
            let transmuted_output: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(output);
            self.finalize_raders(transmuted_input, transmuted_output);
        }
        Ok(())
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Adding the first sample to the DC term uses complex floating-point arithmetic."
    )]
    fn perform_fft_out_of_place(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        unsafe {
            // Specialization workaround: See the comments in FftPlannerAvx::new() for why these calls to array_utils::workaround_transmute are necessary
            let transmuted_input: &mut [Complex<A>] = array_utils::workaround_transmute_mut(input);
            let transmuted_output: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(output);
            self.prepare_raders(transmuted_input, transmuted_output)
        }

        let (first_input, inner_input) = input
            .split_first_mut()
            .expect("Rader's FFT has a nonempty input");
        let (first_output, inner_output) = output
            .split_first_mut()
            .expect("Rader's FFT has a nonempty output");

        // perform the first of two inner FFTs
        let inner_scratch = if !scratch.is_empty() {
            &mut scratch[..]
        } else {
            &mut inner_input[..]
        };
        self.inner_fft
            .process_with_scratch(inner_output, inner_scratch)?;

        // inner_output[0] now contains the sum of elements 1..n. we want the sum of all inputs, so all we need to do is add the first input
        *first_output = inner_output[0] + *first_input;

        // multiply the inner result with our cached setup data
        // also conjugate every entry. this sets us up to do an inverse FFT
        // (because an inverse FFT is equivalent to a normal FFT where you conjugate both the inputs and outputs)
        unsafe {
            // Specialization workaround: See the comments in FftPlannerAvx::new() for why these calls to array_utils::workaround_transmute are necessary
            let transmuted_inner_output: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(inner_input);
            let transmuted_inner_input: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(inner_output);
            avx_vector::pairwise_complex_mul_conjugated(
                transmuted_inner_input,
                transmuted_inner_output,
                &self.twiddles,
            )
        };

        // We need to add the first input value to all output values. We can accomplish this by adding it to the DC input of our inner ifft.
        // Of course, we have to conjugate it, just like we conjugated the complex multiplied above
        inner_input[0] = inner_input[0] + first_input.conj();

        // execute the second FFT
        let inner_scratch = if !scratch.is_empty() {
            scratch
        } else {
            &mut inner_output[..]
        };
        self.inner_fft
            .process_with_scratch(inner_input, inner_scratch)?;

        // copy the final values into the output, reordering as we go
        unsafe {
            // Specialization workaround: See the comments in FftPlannerAvx::new() for why these calls to array_utils::workaround_transmute are necessary
            let transmuted_input: &mut [Complex<A>] = array_utils::workaround_transmute_mut(input);
            let transmuted_output: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(output);
            self.finalize_raders(transmuted_input, transmuted_output);
        }
        Ok(())
    }
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Adding the first sample to the DC term uses complex floating-point arithmetic."
    )]
    fn perform_fft_inplace(
        &self,
        buffer: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        let (scratch, extra_scratch) = scratch.split_at_mut(self.len());
        unsafe {
            // Specialization workaround: See the comments in FftPlannerAvx::new() for why these calls to array_utils::workaround_transmute are necessary
            let transmuted_scratch: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(scratch);
            let transmuted_buffer: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(buffer);
            self.prepare_raders(transmuted_buffer, transmuted_scratch)
        }

        let first_input = buffer[0];

        let truncated_scratch = &mut scratch[1..];

        // perform the first of two inner FFTs
        let inner_scratch = if !extra_scratch.is_empty() {
            extra_scratch
        } else {
            &mut buffer[..]
        };
        self.inner_fft
            .process_with_scratch(truncated_scratch, inner_scratch)?;

        // truncated_scratch[0] now contains the sum of elements 1..n. we want the sum of all inputs, so all we need to do is add the first input
        let first_output = first_input + truncated_scratch[0];

        // multiply the inner result with our cached setup data
        // also conjugate every entry. this sets us up to do an inverse FFT
        // (because an inverse FFT is equivalent to a normal FFT where you conjugate both the inputs and outputs)
        unsafe {
            // Specialization workaround: See the comments in FftPlannerAvx::new() for why these calls to array_utils::workaround_transmute are necessary
            let transmuted_scratch: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(truncated_scratch);
            avx_vector::pairwise_complex_mul_assign_conjugated(transmuted_scratch, &self.twiddles)
        };

        // We need to add the first input value to all output values. We can accomplish this by adding it to the DC input of our inner ifft.
        // Of course, we have to conjugate it, just like we conjugated the complex multiplied above
        truncated_scratch[0] = truncated_scratch[0] + first_input.conj();

        // execute the second FFT
        self.inner_fft
            .process_with_scratch(truncated_scratch, inner_scratch)?;

        // copy the final values into the output, reordering as we go
        buffer[0] = first_output;
        unsafe {
            // Specialization workaround: See the comments in FftPlannerAvx::new() for why these calls to array_utils::workaround_transmute are necessary
            let transmuted_scratch: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(scratch);
            let transmuted_buffer: &mut [Complex<A>] =
                array_utils::workaround_transmute_mut(buffer);
            self.finalize_raders(transmuted_scratch, transmuted_buffer);
        }
        Ok(())
    }
}
boilerplate_avx_fft!(
    RadersAvx2,
    |this: &RadersAvx2<_, _>| this.len,
    |this: &RadersAvx2<_, _>| this.inplace_scratch_len,
    |this: &RadersAvx2<_, _>| this.outofplace_scratch_len,
    |this: &RadersAvx2<_, _>| this.immut_scratch_len
);

#[cfg(test)]
mod unit_tests {
    use num_traits::Float;
    use rand::distr::uniform::SampleUniform;

    use super::*;
    use crate::algorithm::Dft;
    use crate::avx::BluesteinsAvx;
    use crate::test_utils::{BigScratchAlgorithm, check_fft_algorithm};
    use alloc::sync::Arc;

    #[test]
    fn raders_rejects_unrepresentable_f64_gather_indices() {
        // The first index whose imaginary lane exceeds i32::MAX is 2^30.
        // Use a mock so this boundary check needs no sample allocation.
        let inner = BigScratchAlgorithm {
            len: 1_usize << 30,
            inplace_scratch: 0,
            outofplace_scratch: 0,
            immut_scratch: 0,
            direction: FftDirection::Forward,
        };
        assert!(RadersAvx2::<f64, f64>::new(Arc::new(inner)).is_err());
    }

    #[test]
    fn raders_inner_scratch_exceeds_inner_length() {
        // A length-7 transform uses a length-6 convolution. Bluestein's
        // method needs at least 11 lags, rounded up to 12 for AVX f32.
        let direction = FftDirection::Forward;
        let dft = Arc::new(Dft::new(12, direction).expect("valid transform"));
        let inner = BluesteinsAvx::<f32, f32>::new(6, dft).expect("AVX and FMA required");
        assert!(inner.get_inplace_scratch_len() > inner.len());
        let fft = RadersAvx2::<f32, f32>::new(Arc::new(inner)).expect("AVX2 and FMA required");
        check_fft_algorithm(&fft, 7, direction);
    }

    #[test]
    #[cfg_attr(
        all(miri, not(all(target_feature = "avx2", target_feature = "fma"))),
        ignore = "run Miri with RUSTFLAGS='-Ctarget-feature=+avx2,+fma'"
    )]
    fn offset_complex32_gathers() {
        #[cfg(not(miri))]
        if !crate::cpu::avx2() || !crate::cpu::avx_fma() {
            return;
        }

        // Construct Rader directly. A planner can choose a butterfly for 7.
        // Reordering the six nonzero indices takes one four-pair gather
        // and one two-pair tail in each pass.
        let direction = FftDirection::Forward;
        let inner = Dft::new(6, direction).expect("valid inner DFT");
        let fft = RadersAvx2::<f32, f32>::new(Arc::new(inner))
            .expect("AVX2 and FMA required for Rader gather coverage");

        // Both the i64 input permutation and the i32 output permutation
        // read this buffer in mutable out-of-place mode. Make every pair
        // distinct so a missing or reordered lane changes the spectrum.
        #[repr(C, align(8))]
        struct Input {
            guard: u32,
            data: [Complex<f32>; 7],
        }
        let mut input = Input {
            guard: 7,
            data: [1., 2., 3., 4., 5., 6., 7.].map(|x| Complex::new(x, -x)),
        };
        assert_eq!(input.data.as_ptr().addr() % 8, 4);
        let mut expected = input.data;
        Dft::new(7, direction)
            .expect("valid reference DFT")
            .process(&mut expected)
            .expect("one complete transform");

        let mut actual = [Complex::zero(); 7];
        let mut scratch = vec![Complex::zero(); fft.get_outofplace_scratch_len()];
        fft.process_outofplace_with_scratch(&mut input.data, &mut actual, &mut scratch)
            .expect("one complete transform");
        assert_eq!(input.guard, 7);
        for (k, value) in actual.iter().enumerate() {
            assert!((*value - expected[k]).norm() < 1e-4, "bin {k}");
        }
    }

    #[test]
    fn test_raders_avx_f32() {
        for len in 3..100 {
            if math_utils::is_prime(len) {
                test_raders_with_length::<f32>(len, FftDirection::Forward);
                test_raders_with_length::<f32>(len, FftDirection::Inverse);
            }
        }
    }

    #[test]
    fn test_raders_avx_f64() {
        for len in 3..100 {
            if math_utils::is_prime(len) {
                test_raders_with_length::<f64>(len, FftDirection::Forward);
                test_raders_with_length::<f64>(len, FftDirection::Inverse);
            }
        }
    }

    fn test_raders_with_length<T: AvxNum + Float + SampleUniform>(
        len: usize,
        direction: FftDirection,
    ) {
        let inner_fft = Arc::new(
            Dft::new(len.checked_sub(1).expect("Prime length"), direction)
                .expect("valid transform"),
        );
        let fft = RadersAvx2::<T, T>::new(inner_fft).expect("AVX2 and FMA required");

        check_fft_algorithm::<T>(&fft, len, direction);
    }
}
