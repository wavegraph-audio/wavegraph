//! Run a batch of transforms with one reusable scratch buffer.
//!
//! A plan of length `n` consumes one block of `n` complex values per call
//! to its kernel. Peel off whole blocks and check the remainder at the end.
//! This avoids a division by a runtime length on the successful path. An
//! empty batch has no blocks. A zero-length plan ignores all its buffers.

/// Keep diagnostics out of the code generated for each kernel. If both
/// the batch and scratch are too short, report the batch length first.
#[cold]
#[inline(never)]
fn batch_error(n: usize, len: usize, output: usize, required: usize, available: usize) {
    assert_eq!(
        len, output,
        "Provided FFT input buffer and output buffer must have the same length. Got input.len() = {len}, output.len() = {output}"
    );
    assert!(
        len >= n,
        "Provided FFT buffer was too small. Expected len = {n}, got len = {len}"
    );
    assert!(
        len.is_multiple_of(n),
        "Input FFT buffer must be a multiple of FFT length. Expected multiple of {n}, got len = {len}"
    );
    assert!(
        available >= required,
        "Not enough scratch space was provided. Expected scratch len >= {required}, got scratch len = {available}"
    );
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
    mut process: impl FnMut(&mut [T], &mut [T]),
) {
    if n == 0 {
        return;
    }

    let available = scratch.len();
    if len != output.len() || available < required {
        return batch_error(n, len, output.len(), required, available);
    }

    // Both cursors advance by n. Starting them with the same length
    // lets the optimizer eliminate a bounds check on every input block.
    let mut remaining = &mut output[..len];
    let work = &mut scratch[..required];
    while let Some(block) = remaining.split_off_mut(..n) {
        process(block, work);
    }
    if !remaining.is_empty() {
        batch_error(n, len, len, required, available);
    }
}

/// Supply the same block for reads and writes.
#[inline(always)]
pub(crate) fn fft_helper_inplace<T>(
    buffer: &mut [T],
    scratch: &mut [T],
    n: usize,
    required: usize,
    process: impl FnMut(&mut [T], &mut [T]),
) {
    run_blocks(buffer.len(), buffer, scratch, n, required, process);
}

/// Drive the batch from the output and provide a read-only input block.
#[inline(always)]
pub(crate) fn fft_helper_immut<T>(
    mut input: &[T],
    output: &mut [T],
    scratch: &mut [T],
    n: usize,
    required: usize,
    mut process: impl FnMut(&[T], &mut [T], &mut [T]),
) {
    run_blocks(input.len(), output, scratch, n, required, |dest, work| {
        let source = input.split_off(..n).expect("matching input block");
        process(source, dest, work);
    });
}

/// A writable input block can also serve as workspace for the kernel.
#[inline(always)]
pub(crate) fn fft_helper_outofplace<T>(
    mut input: &mut [T],
    output: &mut [T],
    scratch: &mut [T],
    n: usize,
    required: usize,
    mut process: impl FnMut(&mut [T], &mut [T], &mut [T]),
) {
    run_blocks(input.len(), output, scratch, n, required, |dest, work| {
        let source = input.split_off_mut(..n).expect("matching input block");
        process(source, dest, work);
    });
}

/// Some SIMD butterflies compute two independent transforms in parallel.
/// After processing pairs, an odd batch has one whole block left.
#[cfg(any(
    test,
    kani,
    all(target_arch = "x86_64", feature = "sse"),
    all(target_arch = "aarch64", any(feature = "neon", wavegraph_fcma)),
    all(target_arch = "wasm32", feature = "wasm_simd")
))]
#[inline(always)]
pub(crate) fn fft_helper_inplace_unroll2x<T>(
    mut buffer: &mut [T],
    n: usize,
    mut pair: impl FnMut(&mut [T]),
    mut single: impl FnMut(&mut [T]),
) {
    if n == 0 {
        return;
    }

    let len = buffer.len();
    if let Some(width) = n.checked_mul(2) {
        while let Some(blocks) = buffer.split_off_mut(..width) {
            pair(blocks);
        }
    }

    if buffer.len() == n {
        single(buffer);
    } else if !buffer.is_empty() {
        batch_error(n, len, len, 0, 0);
    }
}

/// Process pairs with separate input and output buffers. Both cursors
/// advance by `2 * n`, leaving the same tail length in each buffer.
#[cfg(any(
    test,
    kani,
    all(target_arch = "x86_64", feature = "sse"),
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
) {
    if n == 0 {
        return;
    }

    let len = input.len();
    if len != output.len() {
        return batch_error(n, len, output.len(), 0, 0);
    }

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
    } else if !input.is_empty() {
        batch_error(n, len, len, 0, 0);
    }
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
            },
        );
        assert_eq!(output, [9, 8, 1, 2]);
        assert_eq!(scratch, [3, 4, 7]);
    }

    #[test]
    fn empty_batches_and_zero_length_plans_skip_the_kernel() {
        fft_helper_inplace::<u8>(&mut [], &mut [], 2, 0, |_, _| unreachable!());
        fft_helper_outofplace(&mut [1], &mut [], &mut [], 0, 2, |_, _, _| unreachable!());
    }

    #[test]
    fn odd_batches_use_the_single_butterfly_for_the_tail() {
        let mut batch = [0; 6];
        fft_helper_inplace_unroll2x(&mut batch, 2, |pair| pair.fill(2), |tail| tail.fill(1));
        assert_eq!(batch, [2, 2, 2, 2, 1, 1]);

        let mut output = [0; 6];
        fft_helper_immut_unroll2x(
            &batch,
            &mut output,
            2,
            |src, dst| dst.copy_from_slice(src),
            |src, dst| dst.copy_from_slice(src),
        );
        assert_eq!(output, batch);
    }

    #[test]
    #[should_panic(expected = "Not enough scratch space")]
    fn rejects_short_scratch() {
        fft_helper_inplace(&mut [0; 2], &mut [0], 2, 2, |_, _| unreachable!());
    }

    #[test]
    #[should_panic(expected = "must have the same length")]
    fn rejects_unmatched_buffers() {
        fft_helper_outofplace(
            &mut [0; 2],
            &mut [0; 4],
            &mut [],
            2,
            0,
            |_, _, _| unreachable!(),
        );
    }

    #[test]
    #[should_panic(expected = "must be a multiple")]
    fn rejects_a_partial_final_block() {
        fft_helper_inplace(&mut [0; 5], &mut [], 2, 0, |_, _| {});
    }

    #[test]
    #[should_panic(expected = "must be a multiple")]
    fn rejects_a_partial_block_after_a_pair() {
        fft_helper_immut_unroll2x(&[0; 5], &mut [0; 5], 2, |_, _| {}, |_, _| unreachable!());
    }
}
