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
        },
    );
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
    );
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
    );
    assert!(next.get() == len);
}

#[kani::proof]
#[kani::unwind(2)]
fn zero_length_skips_callbacks() {
    let mut out = [0_u8; 5];
    fft_helper_inplace(&mut out, &mut [], 0, usize::MAX, |_, _| unreachable!());
    fft_helper_immut_unroll2x(
        &[0; 3],
        &mut out,
        0,
        |_, _| unreachable!(),
        |_, _| unreachable!(),
    );
    fft_helper_inplace_unroll2x(&mut out, 0, |_| unreachable!(), |_| unreachable!());

    // An empty batch is valid for any plan, even if doubling n overflows.
    let n: usize = kani::any();
    fft_helper_inplace_unroll2x::<u8>(&mut [], n, |_| unreachable!(), |_| unreachable!());
    fft_helper_immut_unroll2x::<u8>(
        &[],
        &mut [],
        n,
        |_, _| unreachable!(),
        |_, _| unreachable!(),
    );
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
    assert!(called && result == Err(42));
    assert!(output[watch].to_bits() == before);
    kani::cover!(watch == 15, "last output sample on failure");
}
