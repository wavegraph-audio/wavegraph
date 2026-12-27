// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

/// Spectral data for one channel of the current packet. Each plane
/// has exactly half as many bins as the active block has samples.
pub(super) struct DspChannel<'a> {
    pub floor: &'a mut [f32],
    pub residue: &'a mut [f32],
    pub do_not_decode: bool,
}

/// Window two consecutive blocks (Vorbis I, section 4.3).
///
/// The inverse MDCT writes [H, -reverse(H), -reverse(L), -L], where H
/// and L are halves of the DCT-IV. The last two quarters are reflections
/// of one another. Keeping just the third quarter therefore recovers
/// every sample of the previous falling edge, before windowing.
pub(super) fn synth(
    history: &mut [f32],
    previous: usize,
    imdct: &[f32],
    window: &[f32],
    out: &mut [f32],
) {
    // Let p and q be the previous and current quarter lengths. Their
    // centers are p + q samples apart. The two ramps overlap for twice
    // the smaller quarter, centered at the end of the stored quarter.
    let p = previous / 4;
    let q = imdct.len() / 4;
    let k = p.min(q);
    debug_assert_eq!(window.len(), 2 * k);
    debug_assert_eq!(out.len(), p + q);

    // A long block followed by a short one has p - k samples at
    // unity gain before the ramp. For the opposite transition the
    // new block starts its ramp q - k samples into the IMDCT.
    let (prefix, rest) = out.split_at_mut(p - k);
    prefix.copy_from_slice(&history[..p - k]);
    let (ramp, suffix) = rest.split_at_mut(2 * k);
    let current = &imdct[q - k..q + k];

    // The old samples at opposite ends of the ramp are identical.
    // The falling window is the rising window read in reverse order.
    for (i, &old) in history[p - k..p].iter().enumerate() {
        let j = 2 * k - 1 - i;
        ramp[i] = old * window[j] + current[i] * window[i];
        ramp[j] = old * window[i] + current[j] * window[j];
    }

    // Only the short-to-long transition has a unity-gain suffix.
    // The next call uses q samples, so any longer old tail is dead.
    suffix.copy_from_slice(&imdct[q + k..2 * q]);
    history[..q].copy_from_slice(&imdct[2 * q..3 * q]);
}

#[cfg(test)]
mod tests {
    use super::synth;
    use crate::window::fill_window;

    #[test]
    fn folded_overlap_matches_full_blocks() {
        // Exercise every legal pair, including both transitions and
        // equal sizes. Compare against a complete previous right half
        // using its forward indices, independent of the folded reads.
        for prev_exp in 6..=13 {
            for exp in 6..=13 {
                let previous = 1usize << prev_exp;
                let n = 1usize << exp;
                let mut history = [f32::NAN; 2048];
                let mut tail = [0.0; 4096];
                for i in 0..previous / 4 {
                    let value = (f32::from(u16::try_from(i).expect("block index")) - 37.0) / 256.0;
                    history[i] = value;
                    tail[i] = value;
                    tail[previous / 2 - 1 - i] = value;
                }
                let mut pcm = [0.0; 8192];
                for (i, sample) in pcm[..n].iter_mut().enumerate() {
                    *sample = (f32::from(u16::try_from(i).expect("block index")) - 251.0) / 128.0;
                }
                let overlap = previous.min(n) / 2;
                let mut window = [0.0; 4096];
                let win = &mut window[..overlap];
                fill_window(win);
                let mut out = [0.0; 4096];
                let frames = (previous + n) / 4;
                synth(&mut history, previous, &pcm[..n], win, &mut out[..frames]);

                let start = previous.saturating_sub(n) / 4;
                let skip = n.saturating_sub(previous) / 4;
                for (i, &sample) in out[..frames].iter().enumerate() {
                    let expected = if i < start {
                        tail[i]
                    } else if i < start + overlap {
                        let j = i - start;
                        tail[i] * win[overlap - 1 - j] + pcm[skip + j] * win[j]
                    } else {
                        pcm[skip + i]
                    };
                    assert_eq!(
                        sample.to_bits(),
                        expected.to_bits(),
                        "{previous} -> {n}, {i}"
                    );
                }
                assert_eq!(&history[..n / 4], &pcm[n / 2..3 * n / 4]);
            }
        }
    }
}
