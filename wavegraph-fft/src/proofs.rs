//! Check the slices handed to kernels by the production batch helpers.
//! Kani verifies these contracts separately from the SIMD arithmetic.

use crate::{array_utils::into_complex_mut, fft_helper::*};
use core::cell::Cell;
use num_complex::Complex32;

const CAPACITY: usize = 8;

// All complete batches up to eight elements, including empty batches.
fn batch() -> (usize, usize, usize) {
    let n = usize::from(kani::any::<u8>());
    let blocks = usize::from(kani::any::<u8>());
    kani::assume(n > 0 && n <= CAPACITY && blocks <= CAPACITY);
    let len = n * blocks;
    kani::assume(len <= CAPACITY);
    (n, blocks, len)
}

#[kani::proof]
#[kani::unwind(10)]
fn matching_blocks_and_scratch_prefix() {
    let (n, blocks, len) = batch();
    let input = [0_u8; CAPACITY];
    let mut output = [0_u8; CAPACITY];
    let mut scratch = [0_u8; 4];
    let required = usize::from(kani::any::<u8>());
    kani::assume(required <= scratch.len());
    let out_base = output.as_ptr();
    let work_base = scratch.as_ptr();
    let mut next = 0;
    fft_helper_immut(
        &input[..len],
        &mut output[..len],
        &mut scratch,
        n,
        required,
        |src, dst, work| {
            assert!(src.len() == n && dst.len() == n);
            assert!(src.as_ptr() == input.as_ptr().wrapping_add(next));
            assert!(dst.as_ptr() == out_base.wrapping_add(next));
            assert!(work.as_ptr() == work_base && work.len() == required);
            next += n;
            Ok(())
        },
    )
    .expect("valid transform");
    assert!(next == len);
    kani::cover!(
        blocks > 1 && required == 3,
        "reuse a shorter scratch prefix"
    );
}

#[kani::proof]
#[kani::unwind(6)]
fn pair_and_odd_tail() {
    let (n, blocks, len) = batch();
    let input = [0_u8; CAPACITY];
    let mut output = [0_u8; CAPACITY];
    let out_base = output.as_ptr();
    let next = Cell::new(0);
    let check = |src: &[u8], dst: &mut [u8], width: usize| {
        assert!(src.len() == width && dst.len() == width);
        assert!(src.as_ptr() == input.as_ptr().wrapping_add(next.get()));
        assert!(dst.as_ptr() == out_base.wrapping_add(next.get()));
        next.set(next.get() + width);
    };
    fft_helper_immut_unroll2x(
        &input[..len],
        &mut output[..len],
        n,
        |src, dst| check(src, dst, 2 * n),
        |src, dst| {
            assert!(next.get() + n == len && blocks % 2 == 1);
            check(src, dst, n);
        },
    )
    .expect("valid transform");
    assert!(next.get() == len);
    kani::cover!(blocks == 3, "pair followed by a single");
}

#[kani::proof]
#[kani::unwind(6)]
fn in_place_pair_coverage() {
    let (n, blocks, len) = batch();
    let mut data = [0_u8; CAPACITY];
    let base = data.as_ptr();
    let next = Cell::new(0);
    let check = |dst: &mut [u8], width: usize| {
        assert!(dst.len() == width);
        assert!(dst.as_ptr() == base.wrapping_add(next.get()));
        next.set(next.get() + width);
    };
    fft_helper_inplace_unroll2x(
        &mut data[..len],
        n,
        |dst| check(dst, 2 * n),
        |dst| {
            assert!(next.get() + n == len && blocks % 2 == 1);
            check(dst, n);
        },
    )
    .expect("valid transform");
    assert!(next.get() == len);
}

#[kani::proof]
#[kani::unwind(2)]
fn zero_length_skips_callbacks() {
    let mut out = [0_u8; 5];
    fft_helper_inplace(&mut out, &mut [], 0, usize::MAX, |_, _| unreachable!())
        .expect("valid transform");
    fft_helper_immut_unroll2x(
        &[0; 3],
        &mut out,
        0,
        |_, _| unreachable!(),
        |_, _| unreachable!(),
    )
    .expect("valid transform");
    fft_helper_inplace_unroll2x(&mut out, 0, |_| unreachable!(), |_| unreachable!())
        .expect("valid transform");

    // An empty batch is valid for any plan, even if doubling n overflows.
    let n: usize = kani::any();
    fft_helper_inplace_unroll2x::<u8>(&mut [], n, |_| unreachable!(), |_| unreachable!())
        .expect("valid transform");
    fft_helper_immut_unroll2x::<u8>(
        &[],
        &mut [],
        n,
        |_, _| unreachable!(),
        |_, _| unreachable!(),
    )
    .expect("valid transform");
    kani::cover!(n > usize::MAX / 2, "double width does not fit");
}

#[kani::proof]
#[kani::unwind(6)]
fn real_pair_view_preserves_bits() {
    #[repr(C, align(8))]
    struct Frame {
        before: u32,
        samples: [f32; 4],
        after: u32,
    }
    let original: [u32; 4] = kani::any();
    let mut frame = Frame {
        before: 3,
        samples: original.map(f32::from_bits),
        after: 7,
    };
    let i = usize::from(kani::any::<bool>());
    let replacement: [u32; 2] = kani::any();
    let view = into_complex_mut(&mut frame.samples);
    assert!(view.len() == 2);
    assert!(view[i].re.to_bits() == original[2 * i]);
    assert!(view[i].im.to_bits() == original[2 * i + 1]);
    view[i] = Complex32::new(
        f32::from_bits(replacement[0]),
        f32::from_bits(replacement[1]),
    );
    for k in 0..4 {
        let expected = if k / 2 == i {
            replacement[k % 2]
        } else {
            original[k]
        };
        assert!(frame.samples[k].to_bits() == expected);
    }
    assert!(frame.before == 3 && frame.after == 7);
}

/// The caller can reuse the output and retry in software even if the
/// accelerator overwrites every scratch word before returning an error.
#[cfg(feature = "mdct")]
#[kani::proof]
#[kani::unwind(10)]
fn failed_imdct_keeps_output_bits() {
    // Use finite bins and identity rotations to keep Kani's NaN checks on.
    // Initial output and the scratch value supplied by the callback are arbitrary.
    let bins: [f32; 8] = kani::any();
    for bin in bins {
        kani::assume(bin.is_finite());
    }
    let mut output: [f32; 16] = kani::any();
    let watch = usize::from(kani::any::<u8>());
    kani::assume(watch < output.len());
    let before = output[watch].to_bits();
    let mut scratch = [Complex32::new(0.0, 0.0); 4];
    let rotations = [Complex32::new(1.0, 0.0); 4];
    let mut called = false;
    let result =
        crate::mdct::try_imdct_with_fft(&bins, &mut output, &mut scratch, &rotations, |work| {
            assert!(work.len() == 4);
            called = true;
            work.fill(Complex32::new(kani::any(), kani::any()));
            Err(42_u8)
        });
    assert!(called && result == Err(crate::TransformError::Backend(42)));
    assert!(output[watch].to_bits() == before);
    kani::cover!(watch == 15, "last output sample on failure");
}

// A direct specification, independent of the fast paths in validate.
fn expected(
    n: usize,
    input: usize,
    output: usize,
    required: usize,
    available: usize,
) -> Result<(), crate::TransformError> {
    use crate::TransformError::*;
    if n == 0 {
        Ok(())
    } else if input != output {
        Err(LengthMismatch)
    } else if !input.is_multiple_of(n) {
        Err(IncompleteBlock)
    } else if available < required {
        Err(InsufficientScratch)
    } else {
        Ok(())
    }
}

#[kani::proof]
fn batch_layout_all_lengths() {
    use crate::TransformError::*;
    let (n, input, output, required, available) = kani::any();
    let mut multiple = None;
    let actual = validate_with(n, input, output, required, available, |length, divisor| {
        assert!(divisor != 0 && divisor == n && length == input);
        let result = length.is_multiple_of(divisor);
        multiple = Some(result);
        result
    });
    // 0 and n are whole batches. For powers of two, rounding down to a
    // multiple must preserve the input. Every other nontrivial case must
    // actually consult the standard library divisibility predicate.
    let expected = if n == 0 {
        Ok(())
    } else if input != output {
        Err(LengthMismatch)
    } else {
        let whole = if input == 0 || input == n {
            true
        } else if n.is_power_of_two() {
            input & n.wrapping_neg() == input
        } else {
            multiple.expect("general divisibility checked")
        };
        if !whole {
            Err(IncompleteBlock)
        } else if available < required {
            Err(InsufficientScratch)
        } else {
            Ok(())
        }
    };
    assert_eq!(actual, expected);
    kani::cover!(n == 3 && multiple == Some(false), "general remainder");
    kani::cover!(
        n == 0 && input != output && required > available,
        "zero ignores all dimensions"
    );
    kani::cover!(n == 4 && input == 5 && output == 5, "one block and a tail");
    kani::cover!(
        n > usize::MAX / 2 && input == n && actual.is_ok(),
        "one very wide block"
    );
}

// Give the kernel write access to every byte. In particular a stale
// post-loop remainder check would already have changed all three arrays.
#[kani::proof]
#[kani::unwind(8)]
fn rejected_batch_is_atomic() {
    let mut src: [u8; 5] = kani::any();
    let mut dst: [u8; 5] = kani::any();
    let mut work: [u8; 3] = kani::any();
    let before = (src, dst, work);
    let (n, a, b, required, available): (usize, usize, usize, usize, usize) = kani::any();
    kani::assume(a <= src.len() && b <= dst.len() && available <= work.len());
    let error = expected(n, a, b, required, available);
    kani::assume(error.is_err());
    let mut calls = 0;
    let result = fft_helper_outofplace(
        &mut src[..a],
        &mut dst[..b],
        &mut work[..available],
        n,
        required,
        |input, output, scratch| {
            calls += 1;
            input.fill(1);
            output.fill(2);
            scratch.fill(3);
            Ok(())
        },
    );
    assert_eq!(result, error);
    assert_eq!(calls, 0);
    assert_eq!(before, (src, dst, work));
    kani::cover!(
        a == 5 && b == 5 && n == 4 && required == 2 && available == 3,
        "complete block precedes partial tail"
    );
    kani::cover!(n == 1 && a == b && required > available, "short work area");
}

#[kani::proof]
#[kani::unwind(10)]
fn writable_batch_coverage() {
    let (n, _, len) = batch();
    let mut input = [0u8; CAPACITY];
    let mut output = [0u8; CAPACITY];
    let mut work = [0u8; 3];
    let width: usize = kani::any();
    kani::assume(width <= work.len());
    let base = input.as_ptr();
    let dest = output.as_ptr();
    let prefix = work.as_ptr();
    let mut next = 0;
    fft_helper_outofplace(
        &mut input[..len],
        &mut output[..len],
        &mut work,
        n,
        width,
        |src, dst, scratch| {
            assert!(src.len() == n && dst.len() == n);
            assert!(src.as_ptr() == base.wrapping_add(next));
            assert!(dst.as_ptr() == dest.wrapping_add(next));
            assert!(scratch.as_ptr() == prefix && scratch.len() == width);
            next += n;
            Ok(())
        },
    )
    .expect("complete batch");
    assert!(next == len);
    next = 0;
    fft_helper_inplace(&mut input[..len], &mut work, n, width, |block, scratch| {
        assert!(block.len() == n && block.as_ptr() == base.wrapping_add(next));
        assert!(scratch.as_ptr() == prefix && scratch.len() == width);
        next += n;
        Ok(())
    })
    .expect("complete batch");
    assert!(next == len);
    kani::cover!(len == 0 && width != 0, "empty with scratch");
    kani::cover!(n == 1 && len == CAPACITY, "every singleton visited");
}
