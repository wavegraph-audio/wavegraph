//! Validate the entire batch before lending any block to a kernel.
//! Scratch lengths count elements, independent of the number of blocks.

use crate::TransformError;

/// Validation is shared by all five paths. A zero-width plan ignores
/// every argument, including output length and scratch requirements.
#[inline]
pub(crate) fn validate(
    n: usize,
    len: usize,
    output: usize,
    required: usize,
    available: usize,
) -> Result<(), TransformError> {
    validate_with(n, len, output, required, available, usize::is_multiple_of)
}

// Isolate the single general division so a proof can observe its arguments
// and result without encoding a second independent machine-word divider.
#[inline]
pub(crate) fn validate_with(
    n: usize,
    len: usize,
    output: usize,
    required: usize,
    available: usize,
    multiple: impl FnOnce(usize, usize) -> bool,
) -> Result<(), TransformError> {
    if n == 0 {
        return Ok(());
    }
    if len != output {
        return Err(TransformError::LengthMismatch);
    }
    // The common one-block and empty calls need no division. For powers
    // of two only the low log2(n) bits determine the remainder.
    if len != n && len != 0 {
        let complete = if n & n.wrapping_sub(1) == 0 {
            len & n.wrapping_sub(1) == 0
        } else {
            multiple(len, n)
        };
        if !complete {
            return Err(TransformError::IncompleteBlock);
        }
    }
    if available < required {
        return Err(TransformError::InsufficientScratch);
    }
    Ok(())
}

/// Each kernel receives the exact scratch prefix it requested. Driving
/// the loop from the output also works in place, where the output block
/// holds its own input.
#[inline(always)]
fn run_blocks<T>(
    len: usize,
    output: &mut [T],
    scratch: &mut [T],
    n: usize,
    required: usize,
    mut process: impl FnMut(&mut [T], &mut [T]) -> Result<(), TransformError>,
) -> Result<(), TransformError> {
    if n == 0 {
        return Ok(());
    }

    validate(n, len, output.len(), required, scratch.len())?;

    // Both cursors advance by n. Starting them with the same length
    // lets the optimizer eliminate a bounds check on every input block.
    let mut remaining = &mut output[..len];
    let work = &mut scratch[..required];
    if len == n {
        return process(remaining, work);
    }
    while let Some(block) = remaining.split_off_mut(..n) {
        process(block, work)?;
    }
    Ok(())
}

/// Supply the same block for reads and writes.
#[inline(always)]
pub(crate) fn fft_helper_inplace<T>(
    buffer: &mut [T],
    scratch: &mut [T],
    n: usize,
    required: usize,
    process: impl FnMut(&mut [T], &mut [T]) -> Result<(), TransformError>,
) -> Result<(), TransformError> {
    run_blocks(buffer.len(), buffer, scratch, n, required, process)
}

/// Drive the batch from the output and provide a read-only input block.
#[inline(always)]
pub(crate) fn fft_helper_immut<T>(
    mut input: &[T],
    output: &mut [T],
    scratch: &mut [T],
    n: usize,
    required: usize,
    mut process: impl FnMut(&[T], &mut [T], &mut [T]) -> Result<(), TransformError>,
) -> Result<(), TransformError> {
    run_blocks(
        input.len(),
        output,
        scratch,
        n,
        required,
        #[inline(always)]
        |dest, work| {
            let source = input.split_off(..n).expect("matching input block");
            process(source, dest, work)
        },
    )
}

/// A writable input block can also serve as workspace for the kernel.
#[cfg(any(feature = "alloc", test, kani))]
#[inline(always)]
pub(crate) fn fft_helper_outofplace<T>(
    mut input: &mut [T],
    output: &mut [T],
    scratch: &mut [T],
    n: usize,
    required: usize,
    mut process: impl FnMut(&mut [T], &mut [T], &mut [T]) -> Result<(), TransformError>,
) -> Result<(), TransformError> {
    run_blocks(
        input.len(),
        output,
        scratch,
        n,
        required,
        #[inline(always)]
        |dest, work| {
            let source = input.split_off_mut(..n).expect("matching input block");
            process(source, dest, work)
        },
    )
}

/// Some SIMD butterflies compute two independent transforms in parallel.
/// After processing pairs, an odd batch has one whole block left.
#[cfg(any(
    test,
    kani,
    wavegraph_sse,
    all(target_arch = "aarch64", any(feature = "neon", wavegraph_fcma)),
    all(target_arch = "wasm32", feature = "wasm_simd")
))]
#[inline(always)]
pub(crate) fn fft_helper_inplace_unroll2x<T>(
    mut buffer: &mut [T],
    n: usize,
    mut pair: impl FnMut(&mut [T]),
    mut single: impl FnMut(&mut [T]),
) -> Result<(), TransformError> {
    if n == 0 {
        return Ok(());
    }

    validate(n, buffer.len(), buffer.len(), 0, 0)?;
    if let Some(width) = n.checked_mul(2) {
        while let Some(blocks) = buffer.split_off_mut(..width) {
            pair(blocks);
        }
    }

    if buffer.len() == n {
        single(buffer);
    }
    Ok(())
}

/// Process pairs with separate input and output buffers. Both cursors
/// advance by `2 * n`, leaving the same tail length in each buffer.
#[cfg(any(
    test,
    kani,
    wavegraph_sse,
    all(target_arch = "aarch64", any(feature = "neon", wavegraph_fcma)),
    all(target_arch = "wasm32", feature = "wasm_simd")
))]
#[inline(always)]
pub(crate) fn fft_helper_immut_unroll2x<T>(
    mut input: &[T],
    output: &mut [T],
    n: usize,
    mut pair: impl FnMut(&[T], &mut [T]),
    mut single: impl FnMut(&[T], &mut [T]),
) -> Result<(), TransformError> {
    if n == 0 {
        return Ok(());
    }

    let len = input.len();
    validate(n, len, output.len(), 0, 0)?;

    let mut output = &mut output[..len];
    if let Some(width) = n.checked_mul(2) {
        while let Some(dest) = output.split_off_mut(..width) {
            let source = input
                .split_off(..width)
                .expect("matching pair of input blocks");
            pair(source, dest);
        }
    }

    if input.len() == n {
        single(input, output);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successive_blocks_share_only_the_required_scratch_prefix() {
        let mut scratch = [9, 8, 7];
        let mut output = [0; 4];
        fft_helper_immut(
            &[1, 2, 3, 4],
            &mut output,
            &mut scratch,
            2,
            2,
            |src, dst, work| {
                dst.copy_from_slice(work);
                work.copy_from_slice(src);
                Ok(())
            },
        )
        .expect("valid transform");
        assert_eq!(output, [9, 8, 1, 2]);
        assert_eq!(scratch, [3, 4, 7]);
    }

    #[test]
    fn empty_batches_and_zero_length_plans_skip_the_kernel() {
        fft_helper_inplace::<u8>(&mut [], &mut [], 2, 0, |_, _| unreachable!())
            .expect("valid transform");
        fft_helper_outofplace(&mut [1], &mut [], &mut [], 0, 2, |_, _, _| unreachable!())
            .expect("valid transform");
    }

    #[test]
    fn odd_batches_use_the_single_butterfly_for_the_tail() {
        let mut batch = [0; 6];
        fft_helper_inplace_unroll2x(&mut batch, 2, |pair| pair.fill(2), |tail| tail.fill(1))
            .expect("valid transform");
        assert_eq!(batch, [2, 2, 2, 2, 1, 1]);

        let mut output = [0; 6];
        fft_helper_immut_unroll2x(
            &batch,
            &mut output,
            2,
            |src, dst| dst.copy_from_slice(src),
            |src, dst| dst.copy_from_slice(src),
        )
        .expect("valid transform");
        assert_eq!(output, batch);
    }

    #[test]
    fn reject_before_the_first_write() {
        let mut input = [1; 5];
        let mut output = [2; 5];
        let mut scratch = [3; 2];
        assert_eq!(
            fft_helper_inplace(&mut input, &mut scratch, 4, 2, |_, _| unreachable!()),
            Err(TransformError::IncompleteBlock)
        );
        assert_eq!(
            fft_helper_outofplace(
                &mut input,
                &mut output[..4],
                &mut scratch,
                4,
                3,
                |_, _, _| unreachable!()
            ),
            Err(TransformError::LengthMismatch)
        );
        assert_eq!(
            fft_helper_immut(
                &input[..4],
                &mut output[..4],
                &mut scratch,
                4,
                3,
                |_, _, _| unreachable!()
            ),
            Err(TransformError::InsufficientScratch)
        );
        assert_eq!(
            fft_helper_immut_unroll2x(
                &input,
                &mut output,
                2,
                |_, _| unreachable!(),
                |_, _| unreachable!()
            ),
            Err(TransformError::IncompleteBlock)
        );
        assert_eq!(
            fft_helper_inplace_unroll2x(&mut input, 2, |_| unreachable!(), |_| unreachable!()),
            Err(TransformError::IncompleteBlock)
        );
        assert_eq!((input, output, scratch), ([1; 5], [2; 5], [3; 2]));
    }
}
