//! The body of the SIMD `RadixN` implementations, shared by every SIMD backend.
//!
//! We execute one flat transpose akin to a bit reversal, then execute a base FFT, then execute a
//! stack of in-place cross-FFT layers over a single packed twiddle array. Each cross FFT can be
//! a different size, hence the name RadixN.
//!
//! Everything here is generic over `SimdVector`, from `simd_vector.rs`. A backend implements that
//! trait once per vector type and gets the algorithm, so `SimdRadixN` is the only copy of it.
//!
//! A column butterfly processes one or two complex values per vector. With
//! two values per vector, an odd column count leaves a final half vector.
//! Its low half holds the last column. The lanes operate independently,
//! so we can ignore the high half and store only the low result.

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::any::TypeId;

use num_complex::Complex;

use crate::array_utils::{
    TransposeFactor, reverse_remainders, workaround_transmute, workaround_transmute_mut,
};
use crate::common::{FftNum, RadixFactor};
use crate::simd::parallel_fft::ParallelFft;
use crate::simd::simd_array::{SimdComplexArray, SimdComplexArrayMut};
use crate::simd::simd_transpose::{TransposeAlgorithm, table_transpose, unrolled_transpose};
use crate::simd::simd_vector::SimdVector;
use crate::{Fft, FftDirection};

// Both radix planners store all layers in execution order. A layer with
// C columns and radix R covers C * R samples. Its next layer therefore
// has C * R columns. Validate the whole plan before allocating the table.
pub(super) fn plan_layers<V: SimdVector>(
    base_len: usize,
    radices: impl Iterator<Item = usize> + Clone,
    direction: FftDirection,
) -> Result<(usize, Box<[V]>), crate::TransformError> {
    let lanes = V::COMPLEX_PER_VECTOR;
    let mut len = base_len;
    let mut twiddle_count = 0usize;
    for radix in radices.clone() {
        if len == 0 {
            return Err(crate::TransformError::InvalidLength);
        }
        let columns = len;
        len = columns
            .checked_mul(radix)
            .ok_or(crate::TransformError::SizeOverflow)?;

        // Row zero has weight one, leaving R - 1 twiddles per vector
        // column. A partial final column still occupies one full vector.
        let rows = radix
            .checked_sub(1)
            .ok_or(crate::TransformError::SizeOverflow)?;
        let layer_count = columns
            .div_ceil(lanes)
            .checked_mul(rows)
            .ok_or(crate::TransformError::SizeOverflow)?;
        twiddle_count = twiddle_count
            .checked_add(layer_count)
            .ok_or(crate::TransformError::SizeOverflow)?;
    }

    // For column x and row r the phase is x * r / (C * R) turns.
    // Each chunk contains the weights for consecutive columns starting
    // at x. The butterfly only uses the valid lanes of the final chunk.
    core::alloc::Layout::array::<V>(twiddle_count)
        .map_err(|_| crate::TransformError::SizeOverflow)?;
    let mut twiddles = Vec::with_capacity(twiddle_count);
    let mut columns = base_len;
    for radix in radices {
        let layer_len = columns
            .checked_mul(radix)
            .ok_or(crate::TransformError::SizeOverflow)?;
        for x in (0..columns).step_by(lanes) {
            for r in 1..radix {
                twiddles.push(V::make_mixedradix_twiddle_chunk(x, r, layer_len, direction));
            }
        }
        columns = layer_len;
    }
    debug_assert_eq!(twiddles.len(), twiddle_count);
    Ok((len, twiddles.into_boxed_slice()))
}

/// The per-layer cross-FFT kernels, holding whatever precomputed state each radix needs.
pub enum InternalRadixFactor<V: SimdVector> {
    Factor2(V::Butterfly2),
    Factor3(V::Butterfly3),
    Factor4(V::Butterfly4),
    Factor5(V::Butterfly5),
    Factor6(V::Butterfly6),
    Factor7(V::Butterfly7),
}

impl<V: SimdVector> InternalRadixFactor<V> {
    fn radix(&self) -> usize {
        match self {
            InternalRadixFactor::Factor2(_) => 2,
            InternalRadixFactor::Factor3(_) => 3,
            InternalRadixFactor::Factor4(_) => 4,
            InternalRadixFactor::Factor5(_) => 5,
            InternalRadixFactor::Factor6(_) => 6,
            InternalRadixFactor::Factor7(_) => 7,
        }
    }
}

/// FFT algorithm for lengths that factor into small radixes.
/// The vector type selects the arithmetic and the CPU features.
/// Construction checks those features before the plan can be run.
pub struct SimdRadixN<V: SimdVector, T> {
    isa: V::Isa,
    twiddles: Box<[V]>,

    base_fft: Arc<dyn Fft<T> + Send + Sync>,
    base_len: usize,

    transpose_algorithm: TransposeAlgorithm,
    butterflies: Box<[InternalRadixFactor<V>]>,

    len: usize,
    direction: FftDirection,

    inplace_scratch_len: usize,
    outofplace_scratch_len: usize,
    immut_scratch_len: usize,
}

boilerplate_simd_fft!(SimdRadixN);

impl<V: SimdVector, T: FftNum> SimdRadixN<V, T> {
    /// Constructs a SimdRadixN which computes FFTs of length `factor_product * base_fft.len()`.
    pub fn new(factors: &[RadixFactor], base_fft: Arc<dyn Fft<T> + Send + Sync>) -> Self {
        // Internal sanity check: Make sure that the vector's scalar type is T.
        // This struct has two generic parameters V and T, but T must always be V's scalar type,
        // and they are only kept separate to help work around the lack of specialization.
        assert_eq!(TypeId::of::<V::ScalarType>(), TypeId::of::<T>());

        let base_len = base_fft.len();
        let direction = base_fft.fft_direction();
        let (len, twiddles) =
            plan_layers::<V>(base_len, factors.iter().map(RadixFactor::radix), direction)
                .expect("bounded radix plan");

        let mut butterflies = Vec::with_capacity(factors.len());
        for factor in factors {
            butterflies.push(match factor {
                RadixFactor::Factor2 => InternalRadixFactor::Factor2(V::make_butterfly2(direction)),
                RadixFactor::Factor3 => InternalRadixFactor::Factor3(V::make_butterfly3(direction)),
                RadixFactor::Factor4 => InternalRadixFactor::Factor4(V::make_butterfly4(direction)),
                RadixFactor::Factor5 => InternalRadixFactor::Factor5(V::make_butterfly5(direction)),
                RadixFactor::Factor6 => InternalRadixFactor::Factor6(V::make_butterfly6(direction)),
                RadixFactor::Factor7 => InternalRadixFactor::Factor7(V::make_butterfly7(direction)),
            });
        }

        let transpose_algorithm = if let Some(first_factor) = factors.first() {
            if factors.len() > 1 {
                // We have multiple factors, so we have to do a table transpose.

                // set up our list of transpose factors - it's the same list but reversed, and we want to
                // collapse duplicates. Note that we are only de-duplicating adjacent factors: if we're
                // passed 7 * 2 * 7, we can't collapse the sevens because the exact order matters.
                let mut transpose_factors: Vec<TransposeFactor> = Vec::with_capacity(factors.len());
                for f in factors.iter().rev() {
                    if let Some(last) = transpose_factors.last_mut()
                        && last.factor == *f
                    {
                        last.count = last
                            .count
                            .checked_add(1)
                            .expect("radix factor count overflow");
                    } else {
                        transpose_factors.push(TransposeFactor {
                            factor: *f,
                            count: 1,
                        });
                    }
                }

                // Precompute where each column lands. Working this out per call costs two hardware divides
                // and an out-of-line `reverse_remainders` call per column, which is a large share of a
                // short FFT, and much more so on x86 where a 64-bit divide takes tens of cycles.
                let width = len.checked_div(base_len).expect("nonempty base FFT");
                let reversed_columns: Box<[usize]> = (0..width)
                    .map(|x| reverse_remainders(x, &transpose_factors))
                    .collect();
                // Every reversed column must name an output row.
                assert!(reversed_columns.iter().all(|&r| r < width));

                TransposeAlgorithm::TableTranspose(*first_factor, reversed_columns)
            } else {
                // We only have one factor, so we can do an unrolled transpose
                TransposeAlgorithm::UnrolledTranspose(*first_factor)
            }
        } else {
            TransposeAlgorithm::Copy
        };

        // Determine how much scratch space to request from callers.
        let base_inplace_scratch = base_fft.get_inplace_scratch_len();
        // the in-place path transposes into its own scratch and runs the base out of place from
        // there back into the caller's buffer, so it needs the base's out-of-place scratch on top
        let inplace_scratch_len = len
            .checked_add(base_fft.get_outofplace_scratch_len())
            .expect("radix FFT scratch length overflow");
        let outofplace_scratch_len = if base_inplace_scratch > len {
            base_inplace_scratch
        } else {
            0
        };

        Self {
            isa: V::detect(),
            twiddles,

            base_fft,
            base_len,

            transpose_algorithm,
            butterflies: butterflies.into_boxed_slice(),

            len,
            direction,

            inplace_scratch_len,
            outofplace_scratch_len,
            immut_scratch_len: base_inplace_scratch,
        }
    }

    /// The flat transpose that reorders the input down to base-sized chunks.
    #[inline(always)]
    fn transpose(&self, input: &[Complex<T>], output: &mut [Complex<T>]) {
        let input = workaround_transmute(input);
        let output = workaround_transmute_mut(output);

        match &self.transpose_algorithm {
            TransposeAlgorithm::Copy => {
                output.copy_from_slice(input);
            }
            TransposeAlgorithm::UnrolledTranspose(unroll_factor) => match *unroll_factor {
                RadixFactor::Factor2 => unrolled_transpose::<V, 2>(self.base_len, input, output),
                RadixFactor::Factor3 => unrolled_transpose::<V, 3>(self.base_len, input, output),
                RadixFactor::Factor4 => unrolled_transpose::<V, 4>(self.base_len, input, output),
                RadixFactor::Factor5 => unrolled_transpose::<V, 5>(self.base_len, input, output),
                RadixFactor::Factor6 => unrolled_transpose::<V, 6>(self.base_len, input, output),
                RadixFactor::Factor7 => unrolled_transpose::<V, 7>(self.base_len, input, output),
            },
            TransposeAlgorithm::TableTranspose(unroll_factor, reversed_columns) => {
                match *unroll_factor {
                    RadixFactor::Factor2 => {
                        table_transpose::<V, 2>(self.base_len, reversed_columns, input, output)
                    }
                    RadixFactor::Factor3 => {
                        table_transpose::<V, 3>(self.base_len, reversed_columns, input, output)
                    }
                    RadixFactor::Factor4 => {
                        table_transpose::<V, 4>(self.base_len, reversed_columns, input, output)
                    }
                    RadixFactor::Factor5 => {
                        table_transpose::<V, 5>(self.base_len, reversed_columns, input, output)
                    }
                    RadixFactor::Factor6 => {
                        table_transpose::<V, 6>(self.base_len, reversed_columns, input, output)
                    }
                    RadixFactor::Factor7 => {
                        table_transpose::<V, 7>(self.base_len, reversed_columns, input, output)
                    }
                }
            }
        }
    }

    /// The stack of in-place cross-FFT layers, run after the base FFTs.
    #[inline(always)]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Each layer repeats the checked lengths and twiddle counts from plan_layers."
    )]
    fn cross_ffts(&self, output: &mut [Complex<T>]) {
        let out: &mut [Complex<V::ScalarType>] = workaround_transmute_mut(output);

        let mut cross_fft_len = self.base_len;
        let mut layer_twiddles: &[V] = &self.twiddles;

        for factor in self.butterflies.iter() {
            let num_columns = cross_fft_len;
            cross_fft_len *= factor.radix();

            // Dispatch once per layer rather than once per chunk, so each layer runs a single
            // monomorphized loop over its chunks.
            match factor {
                InternalRadixFactor::Factor2(butterfly) => cross_layer_chunks::<V, 2>(
                    self.isa,
                    out,
                    layer_twiddles,
                    num_columns,
                    butterfly,
                ),
                InternalRadixFactor::Factor3(butterfly) => cross_layer_chunks::<V, 3>(
                    self.isa,
                    out,
                    layer_twiddles,
                    num_columns,
                    butterfly,
                ),
                InternalRadixFactor::Factor4(butterfly) => cross_layer_chunks::<V, 4>(
                    self.isa,
                    out,
                    layer_twiddles,
                    num_columns,
                    butterfly,
                ),
                InternalRadixFactor::Factor5(butterfly) => cross_layer_chunks::<V, 5>(
                    self.isa,
                    out,
                    layer_twiddles,
                    num_columns,
                    butterfly,
                ),
                InternalRadixFactor::Factor6(butterfly) => cross_layer_chunks::<V, 6>(
                    self.isa,
                    out,
                    layer_twiddles,
                    num_columns,
                    butterfly,
                ),
                InternalRadixFactor::Factor7(butterfly) => cross_layer_chunks::<V, 7>(
                    self.isa,
                    out,
                    layer_twiddles,
                    num_columns,
                    butterfly,
                ),
            }

            // skip past all the twiddle factors used in this layer
            let twiddle_offset = num_columns.div_ceil(V::COMPLEX_PER_VECTOR) * (factor.radix() - 1);
            layer_twiddles = &layer_twiddles[twiddle_offset..];
        }
    }

    #[inline(always)]
    pub fn process_single_immutable(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        self.transpose(input, output);
        self.base_fft.process_with_scratch(output, scratch)?;
        self.cross_ffts(output);
        Ok(())
    }

    #[inline(always)]
    pub fn process_single_outofplace(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        self.transpose(input, output);
        // the input is free once the transpose is done, so use it as base scratch
        // when we weren't handed any of our own
        let base_scratch = if !scratch.is_empty() { scratch } else { input };
        self.base_fft.process_with_scratch(output, base_scratch)?;
        self.cross_ffts(output);
        Ok(())
    }

    #[inline(always)]
    pub fn process_single(
        &self,
        buffer: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        let (transposed, inner_scratch) = scratch.split_at_mut(self.len());
        self.transpose(buffer, transposed);
        // Run the base out of place, from the scratch back into the caller's chunk.
        // The cross layers are then in place on the chunk, and the whole thing ends
        // where the caller wants it without a final copy.
        self.base_fft
            .process_outofplace_with_scratch(transposed, buffer, inner_scratch)?;
        self.cross_ffts(buffer);
        Ok(())
    }
    #[inline(always)]
    pub fn get_inplace_scratch_len(&self) -> usize {
        self.inplace_scratch_len
    }
    #[inline(always)]
    pub fn get_outofplace_scratch_len(&self) -> usize {
        self.outofplace_scratch_len
    }
    #[inline(always)]
    pub fn get_immutable_scratch_len(&self) -> usize {
        self.immut_scratch_len
    }
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.len
    }
    #[inline(always)]
    pub fn fft_direction(&self) -> FftDirection {
        self.direction
    }
}

/// Run `cross_layer` over every chunk of `data`, each `num_columns * RADIX` long.
///
/// This is `chunks_exact_mut` without the divide it does to find the chunk count. At short lengths
/// that one divide per layer is a measurable share of the whole FFT.
///
#[inline(always)]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The layer length is a nonzero product checked when the plan was built."
)]
pub fn cross_layer_chunks<V: SimdVector, const RADIX: usize>(
    isa: V::Isa,
    data: &mut [Complex<V::ScalarType>],
    twiddles: &[V],
    num_columns: usize,
    butterfly: &impl ParallelFft<V, RADIX>,
) {
    let chunk_len = num_columns * RADIX;
    let mut rest = data;
    while rest.len() >= chunk_len {
        let (chunk, tail) = rest.split_at_mut(chunk_len);
        cross_layer::<V, RADIX>(isa, chunk, twiddles, num_columns, butterfly);
        rest = tail;
    }
    debug_assert!(rest.is_empty());
}

// It would be ideal to declare gather_and_twiddle() as a lambda and use std::array::from_fn inside,
// but that approach failed to inline on wasm simd, causing a horrible performance regression
#[inline(always)]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Each row contributes one full vector and rows 1 through RADIX - 1 have matching table entries."
)]
fn gather_and_twiddle<V: SimdVector, const RADIX: usize>(
    isa: V::Isa,
    data: &[Complex<V::ScalarType>],
    twiddles: &[V],
    num_columns: usize,
    idx: usize,
    tw_base: usize,
) -> [V; RADIX] {
    let mut arr = [V::zero_vector(); RADIX];

    // The row-0 twiddle is always 1, so it's neither stored nor applied.
    arr[0] = data.load(idx);

    for (r, slot) in arr.iter_mut().enumerate().skip(1) {
        let v = data.load(idx + r * num_columns);
        *slot = V::mul_complex(isa, v, twiddles[tw_base + r - 1]);
    }
    arr
}

// Four rows are common to both radix plans. When every column fills a
// register, split the matrix into equal rows of whole registers once.
// This gives the inner loop a single bound for every load and store.
// A row still has the alignment of a complex sample, including at an
// offset of four bytes from an eight-byte boundary.
#[inline(always)]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "registers contain one or two complex samples"
)]
fn full_rows<V: SimdVector, const RADIX: usize, const LANES: usize>(
    isa: V::Isa,
    data: &mut [Complex<V::ScalarType>],
    twiddles: &[V],
    butterfly: &impl ParallelFft<V, RADIX>,
) {
    // A column needs three factors. The factor for row zero is one.
    let (groups, tail) = data.as_chunks_mut::<LANES>();
    let count = groups.len() / 4;
    let (a, rest) = groups.split_at_mut(count);
    let (b, rest) = rest.split_at_mut(count);
    let (c, d) = rest.split_at_mut(count);
    assert!(tail.is_empty() && d.len() == count);
    let factors = &twiddles.as_chunks::<3>().0[..count];

    // A single-sample register ignores the second argument. For a pair
    // of samples these are the two independent columns of the transform.
    for (i, &[w1, w2, w3]) in factors.iter().enumerate() {
        let mut rows = [V::zero_vector(); RADIX];
        rows[0] = V::from_pair(a[i][0], a[i][LANES - 1]);
        rows[1] = V::mul_complex(isa, V::from_pair(b[i][0], b[i][LANES - 1]), w1);
        rows[2] = V::mul_complex(isa, V::from_pair(c[i][0], c[i][LANES - 1]), w2);
        rows[3] = V::mul_complex(isa, V::from_pair(d[i][0], d[i][LANES - 1]), w3);
        let out = butterfly.parallel_fft(rows);
        for (index, dest) in [&mut a[i], &mut b[i], &mut c[i], &mut d[i]]
            .into_iter()
            .enumerate()
        {
            dest.copy_from_slice(&out[index].to_pair()[..LANES]);
        }
    }
}

/// One cross-FFT layer: for each vector of columns, gather RADIX rows strided by `num_columns`,
/// apply the twiddles, run the column butterfly, scatter back.
///
/// Unrolled two vectors at a time, which is what the SIMD Radix4's `butterfly_4` does and is what
/// gets the two independent dependency chains needed to keep the FMA pipeline busy.
#[inline(always)]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The checked layer dimensions bound all row offsets and each partial vector has its own twiddle chunk."
)]
fn cross_layer<V: SimdVector, const RADIX: usize>(
    isa: V::Isa,
    mut data: &mut [Complex<V::ScalarType>],
    twiddles: &[V],
    num_columns: usize,
    butterfly: &impl ParallelFft<V, RADIX>,
) {
    let complex_per_vector = V::COMPLEX_PER_VECTOR;
    if RADIX == 4 {
        if complex_per_vector == 1 {
            return full_rows::<V, RADIX, 1>(isa, data, twiddles, butterfly);
        }
        if num_columns.is_multiple_of(2) {
            return full_rows::<V, RADIX, 2>(isa, data, twiddles, butterfly);
        }
    }
    // the whole vector columns, and then the column an inexact count leaves over
    let num_vector_columns = num_columns / complex_per_vector;
    let partial_columns = num_columns % complex_per_vector;
    let tw_stride = RADIX - 1;

    // A vector holds one or two complex numbers, so the leftover is at most a single column
    debug_assert!(partial_columns <= 1);
    debug_assert!(twiddles.len() >= num_columns.div_ceil(complex_per_vector) * tw_stride);

    if V::RADIXN_CROSS_LAYER_UNROLL {
        let (unroll_count, unroll_remainder) = (num_vector_columns / 2, num_vector_columns % 2);
        for i in 0..unroll_count {
            let vcol = i * 2;
            let idx = vcol * complex_per_vector;

            let a = gather_and_twiddle(isa, data, twiddles, num_columns, idx, vcol * tw_stride);
            let b = gather_and_twiddle(
                isa,
                data,
                twiddles,
                num_columns,
                idx + complex_per_vector,
                (vcol + 1) * tw_stride,
            );

            let a = butterfly.parallel_fft(a);
            let b = butterfly.parallel_fft(b);

            for (r, (a_row, b_row)) in a.iter().zip(b.iter()).enumerate() {
                data.store(*a_row, idx + r * num_columns);
                data.store(*b_row, idx + complex_per_vector + r * num_columns);
            }
        }

        // an odd vector column count leaves one behind
        if unroll_remainder > 0 {
            let vcol = unroll_count * 2;
            let idx = vcol * complex_per_vector;
            let a = butterfly.parallel_fft(gather_and_twiddle(
                isa,
                data,
                twiddles,
                num_columns,
                idx,
                vcol * tw_stride,
            ));
            for (r, a_row) in a.iter().enumerate() {
                data.store(*a_row, idx + r * num_columns);
            }
        }
    } else {
        for i in 0..num_vector_columns {
            let vcol = i;
            let idx = vcol * complex_per_vector;

            let a = gather_and_twiddle(isa, data, twiddles, num_columns, idx, vcol * tw_stride);

            let a = butterfly.parallel_fft(a);

            for (r, a_row) in a.iter().enumerate() {
                data.store(*a_row, idx + r * num_columns);
            }
        }
    };

    // A column count that isn't a whole number of vectors leaves a single column, so it can't be
    // loaded or stored as a vector: a full load of the last row would run past the end of the
    // buffer, and a full store would overwrite the first column of the next row. Load and store
    // only the low half instead. The butterfly is the same one, since it works down the columns
    // and the halves of a vector never interact. Only f32 ever gets here, since a vector holds a
    // single complex f64 and a count of those is always exact.
    if partial_columns > 0 {
        let vcol = num_vector_columns;
        let idx = vcol * complex_per_vector;
        let tw_base = vcol * tw_stride;
        let rows: [V; RADIX] = core::array::from_fn(|r| {
            let v: V = data.load1_lo(idx + r * num_columns);
            if r == 0 {
                v
            } else {
                V::mul_complex(isa, v, twiddles[tw_base + r - 1])
            }
        });
        let a = butterfly.parallel_fft(rows);
        for (r, a_row) in a.iter().enumerate() {
            data.store1_lo(*a_row, idx + r * num_columns);
        }
    }
}

/// The test bodies, shared the same way the algorithm is. Every backend runs all of them, from a
/// thin test function per body that names its own vector types. The bodies that exercise both
/// element types take both vector types, so `V32` is always the f32 vector and `V64` the f64 one.
#[cfg(test)]
pub mod test_bodies {
    use super::*;
    use crate::test_utils::{check_fft_algorithm, construct_base};
    use num_traits::Float;
    use rand::distr::uniform::SampleUniform;

    type NewFn<T> =
        dyn Fn(&[RadixFactor], Arc<dyn Fft<T> + Send + Sync>) -> Arc<dyn Fft<T> + Send + Sync>;

    #[test]
    fn rejects_length_overflow_before_allocating_twiddles() {
        // Only the second layer overflows. Both lengths must be checked
        // before allocating the large table for the first layer.
        assert_eq!(
            plan_layers::<Complex<f32>>(usize::MAX / 2, [2, 3].into_iter(), FftDirection::Forward),
            Err(crate::TransformError::SizeOverflow)
        );
    }

    #[test]
    fn rejects_zero_column_layer() {
        assert_eq!(
            plan_layers::<Complex<f32>>(0, [2].into_iter(), FftDirection::Forward),
            Err(crate::TransformError::InvalidLength)
        );
    }

    const FACTOR_LIST: &[RadixFactor] = &[
        RadixFactor::Factor2,
        RadixFactor::Factor3,
        RadixFactor::Factor4,
        RadixFactor::Factor5,
        RadixFactor::Factor6,
        RadixFactor::Factor7,
    ];

    /// Every empty, one-factor and two-factor recipe over each of `bases`, both directions.
    pub fn factor_pairs<V>(bases: &[usize], new_fn: &NewFn<V::ScalarType>)
    where
        V: SimdVector,
        V::ScalarType: Float + SampleUniform,
    {
        for base in bases {
            let base_forward = construct_base(*base, FftDirection::Forward);
            let base_inverse = construct_base(*base, FftDirection::Inverse);

            check::<V>(&[], Arc::clone(&base_forward), new_fn);
            check::<V>(&[], Arc::clone(&base_inverse), new_fn);

            for factor_a in FACTOR_LIST {
                check::<V>(&[*factor_a], Arc::clone(&base_forward), new_fn);
                check::<V>(&[*factor_a], Arc::clone(&base_inverse), new_fn);

                for factor_b in FACTOR_LIST {
                    let factors = &[*factor_a, *factor_b];
                    check::<V>(factors, Arc::clone(&base_forward), new_fn);
                    check::<V>(factors, Arc::clone(&base_inverse), new_fn);
                }
            }
        }
    }

    /// The base doesn't have to be a scratch-free butterfly. A composite base is a recursive
    /// recipe that needs its own scratch, which is the case `design_radixn` hits whenever a length
    /// has factors above 7 (for example 11 * 13 = 143).
    pub fn composite_base<V32, V64>(
        new_fn32: &NewFn<V32::ScalarType>,
        new_fn64: &NewFn<V64::ScalarType>,
    ) where
        V32: SimdVector<ScalarType = f32>,
        V64: SimdVector<ScalarType = f64>,
    {
        let mut planner64 = crate::FftPlannerScalar::<f64>::new();
        let mut planner32 = crate::FftPlannerScalar::<f32>::new();

        for direction in [FftDirection::Forward, FftDirection::Inverse] {
            // odd base, so f32 runs its partial column path with a composite base too
            for base_len in [143, 55, 65] {
                let base = planner64
                    .plan_fft(base_len, direction)
                    .expect("valid transform");
                assert!(
                    base.get_inplace_scratch_len() > 0,
                    "base {} was expected to need scratch",
                    base_len
                );
                check::<V64>(
                    &[RadixFactor::Factor6, RadixFactor::Factor4],
                    base,
                    new_fn64,
                );

                let base = planner32
                    .plan_fft(base_len, direction)
                    .expect("valid transform");
                check::<V32>(
                    &[RadixFactor::Factor6, RadixFactor::Factor4],
                    base,
                    new_fn32,
                );
            }

            // even base
            for base_len in [22, 26, 110] {
                let base = planner32
                    .plan_fft(base_len, direction)
                    .expect("valid transform");
                assert!(
                    base.get_inplace_scratch_len() > 0,
                    "base {} was expected to need scratch",
                    base_len
                );
                check::<V32>(
                    &[RadixFactor::Factor3, RadixFactor::Factor4],
                    base,
                    new_fn32,
                );

                let base = planner64
                    .plan_fft(base_len, direction)
                    .expect("valid transform");
                check::<V64>(
                    &[RadixFactor::Factor3, RadixFactor::Factor4],
                    base,
                    new_fn64,
                );
            }
        }
    }

    /// The recipes the spike was benchmarked on, so the layer shapes that actually matter stay
    /// covered. The benchmarked lengths used much bigger bases, but the base is just a butterfly
    /// that the other tests already cover, so a small one is used here. That keeps the naive `Dft`
    /// the result is checked against affordable.
    pub fn large_recipes<V32, V64>(
        new_fn32: &NewFn<V32::ScalarType>,
        new_fn64: &NewFn<V64::ScalarType>,
    ) where
        V32: SimdVector<ScalarType = f32>,
        V64: SimdVector<ScalarType = f64>,
    {
        use RadixFactor::*;
        // (factors, f64 base, f32 base). The f32 bases alternate between even and odd, so both the
        // whole-vector and the partial column path are covered at every one of these depths.
        let cases: [(&[RadixFactor], usize, usize); 5] = [
            (&[Factor6, Factor6, Factor6], 1, 3),          // 216, 648
            (&[Factor6, Factor5, Factor5], 1, 2),          // 150, 300
            (&[Factor6, Factor6, Factor4], 1, 3),          // 144, 432
            (&[Factor6, Factor6, Factor3], 1, 2),          // 108, 216
            (&[Factor6, Factor6, Factor6, Factor4], 1, 1), // 864, 864
        ];
        recipes::<V32, V64>(&cases, new_fn32, new_fn64);
    }

    /// The deepest benchmarked recipe, six layers. A base of 1 still leaves 14400 points, and the
    /// naive `Dft` they are checked against takes minutes on a debug build, so this one is kept out
    /// of the normal run. Run it with
    /// `cargo test --release -- --ignored radixn_six_layers`.
    pub fn six_layers<V32, V64>(
        new_fn32: &NewFn<V32::ScalarType>,
        new_fn64: &NewFn<V64::ScalarType>,
    ) where
        V32: SimdVector<ScalarType = f32>,
        V64: SimdVector<ScalarType = f64>,
    {
        use RadixFactor::*;
        let cases: [(&[RadixFactor], usize, usize); 1] = [(
            &[Factor6, Factor6, Factor5, Factor5, Factor4, Factor4],
            1,
            1,
        )]; // 14400, 14400
        recipes::<V32, V64>(&cases, new_fn32, new_fn64);
    }

    /// Runs each (factors, f64 base, f32 base) case in both directions.
    fn recipes<V32, V64>(
        cases: &[(&[RadixFactor], usize, usize)],
        new_fn32: &NewFn<V32::ScalarType>,
        new_fn64: &NewFn<V64::ScalarType>,
    ) where
        V32: SimdVector<ScalarType = f32>,
        V64: SimdVector<ScalarType = f64>,
    {
        for (factors, base64, base32) in cases {
            for direction in [FftDirection::Forward, FftDirection::Inverse] {
                check::<V64>(factors, construct_base(*base64, direction), new_fn64);
                check::<V32>(factors, construct_base(*base32, direction), new_fn32);
            }
        }
    }

    fn check<V>(
        factors: &[RadixFactor],
        base_fft: Arc<dyn Fft<V::ScalarType> + Send + Sync>,
        new_fn: &NewFn<V::ScalarType>,
    ) where
        V: SimdVector,
        V::ScalarType: Float + SampleUniform,
    {
        let len = factors
            .iter()
            .try_fold(base_fft.len(), |n, f| n.checked_mul(f.radix()))
            .expect("small test FFT");
        let direction = base_fft.fft_direction();
        let fft = new_fn(factors, base_fft);

        check_fft_algorithm::<V::ScalarType>(fft.as_ref(), len, direction);
    }
}
