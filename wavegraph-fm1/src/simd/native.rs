//! Word-aligned, synchronous pi32v2 block operations.

use super::{Dsp, I24, Operations, Software, Supersaw};

core::arch::global_asm!(include_str!("kernels.S"), options(raw));

unsafe extern "C" {
    fn wavegraph_mix_q23_pairs(out: *mut I24, a: *const I24, b: *const I24, pairs: usize);
    fn wavegraph_half_q23_pairs(out: *mut I24, input: *const I24, pairs: usize);
    fn wavegraph_add_side(wet: *mut [i32; 2], side: *const I24, frames: usize, headroom: u32);
}

pub(super) static PAIRED: Operations = Operations {
    mix,
    gain,
    add_side,
    // SAFETY: Kernels::detect selects this table only for the measured board profile.
    supersaw: |tuning| unsafe { Supersaw::new(tuning).with_paired_ramps() },
};

// Short spans are cheaper in Rust. All kernels accept four-byte alignment;
// a sub-slice starting on an odd frame does not need a scalar prologue.
const MIN_FRAMES: usize = 8;

fn mix(a: &[I24], b: &[I24], out: &mut [I24]) {
    let len = out.len().min(a.len()).min(b.len());
    let even = if len >= MIN_FRAMES { len & !1 } else { 0 };
    if even != 0 {
        // SAFETY: I24 is transparent over i32. All three slices cover the
        // even prefix, and the exclusive destination cannot alias a source.
        unsafe {
            wavegraph_mix_q23_pairs(out.as_mut_ptr(), a.as_ptr(), b.as_ptr(), even / 2);
        }
    }
    super::mix_q23(&a[even..len], &b[even..len], &mut out[even..len]);
}

fn gain(input: &[I24], level: u8, out: &mut [I24]) {
    let len = input.len().min(out.len());
    if level != 64 || len < MIN_FRAMES {
        return Software.gain(input, level, out);
    }
    let even = len & !1;
    // SAFETY: the input and exclusive output each contain this many complete pairs.
    unsafe {
        wavegraph_half_q23_pairs(out.as_mut_ptr(), input.as_ptr(), even / 2);
    }
    if even < len {
        out[even] = I24::new_unchecked(input[even].inner() >> 1);
    }
}

fn add_side(wet: &mut [[i32; 2]], side: &[I24], headroom: u8) {
    let len = wet.len().min(side.len());
    if len < MIN_FRAMES {
        return super::add_side(wet, side, headroom);
    }
    // SAFETY: the word-aligned stereo destination and side source cover len
    // frames. Q23 shifted by at most seven bits can be negated exactly.
    unsafe {
        wavegraph_add_side(wet.as_mut_ptr(), side.as_ptr(), len, u32::from(headroom));
    }
}
