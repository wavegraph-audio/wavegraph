// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

pub struct DspChannel<S> {
    /// The channel floor buffer.
    pub floor: S,
    /// The channel residue buffer.
    pub residue: S,
    /// Do not decode!
    pub do_not_decode: bool,
    /// The output buffer for the IMDCT.
    pub imdct: S,
    /// Samples saved from the last IMDCT for overlap-add.
    pub overlap: S,
    /// Short block size.
    pub bs0: usize,
    /// Long block size.
    pub bs1: usize,
}

impl<S: core::ops::DerefMut<Target = [f32]>> DspChannel<S> {
    pub fn synth(
        &mut self,
        block_flag: bool,
        prev_block_flag: bool,
        windows: [&[f32]; 2],
        imdct: impl FnOnce(&[f32], &mut [f32]),
        buf: &mut [f32],
    ) {
        // Block size of the current block.
        let bs = if block_flag { self.bs1 } else { self.bs0 };

        // Perform the inverse MDCT on the audio spectrum.
        imdct(&self.floor[..bs / 2], &mut self.imdct[..bs]);

        // Overlap-add and windowing with the previous buffer.
        let win = windows[usize::from(block_flag && prev_block_flag)];

        if prev_block_flag == block_flag {
            // Both the previous and current blocks are either short or long, or there was no
            // previous block. In the former case, there is a complete overlap, in the latter, the
            // current block will only be windowed.
            overlap_add(buf, &self.overlap[..bs / 2], &self.imdct[..bs / 2], win);
        } else if prev_block_flag && !block_flag {
            // The previous block is long and the current block is short.
            let start = (self.bs1 - self.bs0) / 4;
            let end = start + self.bs0 / 2;

            // Unity samples (no overlap).
            buf[..start].copy_from_slice(&self.overlap[..start]);

            // Overlapping samples.
            overlap_add(
                &mut buf[start..],
                &self.overlap[start..end],
                &self.imdct[..self.bs0 / 2],
                win,
            );
        } else {
            // The previous block is short and the current block is long.
            let start = (self.bs1 - self.bs0) / 4;
            let end = start + self.bs0 / 2;

            // Overlapping samples.
            overlap_add(
                &mut buf[..self.bs0 / 2],
                &self.overlap[..self.bs0 / 2],
                &self.imdct[start..end],
                win,
            );

            // Unity samples (no overlap).
            buf[self.bs0 / 2..].copy_from_slice(&self.imdct[end..self.bs1 / 2]);
        }

        // Save right-half of IMDCT buffer for later.
        self.overlap[..bs / 2].copy_from_slice(&self.imdct[bs / 2..bs]);
    }
}

#[inline(always)]
fn overlap_add(out: &mut [f32], left: &[f32], right: &[f32], win: &[f32]) {
    assert!(left.len() == right.len());
    assert!(left.len() == win.len());
    assert!(left.len() == out.len());

    let iter = left
        .iter()
        .zip(right)
        .zip(win.iter().rev())
        .zip(win)
        .zip(out);

    for ((((&s0, &s1), &w0), &w1), out) in iter {
        *out = s0 * w0 + s1 * w1;
    }
}
