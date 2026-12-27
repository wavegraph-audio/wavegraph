// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// Previous Author: Kostya Shishkov <kostya.shiskov@gmail.com>
//
// This source file includes code originally written for the NihAV
// project. With the author's permission, it has been relicensed for,
// and ported to the Symphonia project.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use wavegraph_codec::dsp::TransformError;
use wavegraph_codec::dsp::{
    complex::Complex,
    mdct::{imdct_with_scratch, try_imdct_with_fft},
};

use crate::common::*;
use crate::tables::*;

const SHORT_WIN_POINT0: usize = 512 - 64;
const SHORT_WIN_POINT1: usize = 512 + 64;

// Borrow the external dispatcher only for this packet. Sharing the
// synthesis loop keeps the long and short overlap code in flash once
// even when the program uses both software and hardware.
type Forward<'a, E> = dyn FnMut(&mut [Complex<f32>]) -> Result<(), E> + 'a;

pub enum Fft<'a, E> {
    Software,
    External(&'a mut Forward<'a, E>),
}

impl<E> Fft<'_, E> {
    fn inverse(
        &mut self,
        bins: &[f32],
        pcm: &mut [f32],
        work: &mut [Complex<f32>],
        rotations: &[Complex<f32>],
    ) -> Result<(), TransformError<E>> {
        // Both paths keep the same gain and rotations. Only the N/2
        // complex forward transform changes.
        match self {
            Self::Software => imdct_with_scratch(bins, pcm, work, rotations, &FFT_ROOTS)
                .map_err(|error| error.map_backend(|never| match never {})),
            Self::External(fft) => try_imdct_with_fft(bins, pcm, work, rotations, fft),
        }
    }
}

/// AAC-LC overlap for one channel (ISO/IEC 14496-3, section 4.6.11).
/// A long falling window needs 512 independent unwindowed samples.
/// A short fall ends at sample 448 + 128, including its 128-sample
/// taper. The flag describes the previous packet, even after a seek.
#[derive(Clone)]
pub struct Delay {
    samples: [f32; SHORT_WIN_POINT1],
    mirrored: bool,
}

impl Delay {
    pub const EMPTY: Self = Self {
        samples: [0.0; SHORT_WIN_POINT1],
        mirrored: false,
    };

    // The inverse MDCT ends in [-reverse(L), -L] for the lower
    // half L of the DCT-IV. These quarters mirror exactly before
    // windowing. Apply the old falling window once, on consumption.
    #[inline]
    fn sample(&self, i: usize, window: &[f32; 1024]) -> f32 {
        if self.mirrored {
            let j = 1023 - i;
            self.samples[i.min(j)] * window[j]
        } else if i < SHORT_WIN_POINT1 {
            self.samples[i]
        } else {
            0.0
        }
    }
}

pub struct Dsp<'a> {
    pub scratch: &'a mut [Complex<f32>; 512],
    pub pcm: &'a mut [f32; 2048],
}

impl Dsp<'_> {
    #[allow(clippy::cognitive_complexity, clippy::too_many_arguments)]
    pub fn synth<E>(
        &mut self,
        coeffs: &[f32; 1024],
        delay: &mut Delay,
        seq: u8,
        window_shape: bool,
        prev_window_shape: bool,
        dst: &mut [f32],
        fft: &mut Fft<'_, E>,
    ) -> Result<(), TransformError<E>> {
        let short_win = match window_shape {
            true => &KBD_SHORT,
            false => &SINE_SHORT,
        };

        let (prev_long_win, prev_short_win) = match prev_window_shape {
            true => (&KBD_LONG, &KBD_SHORT),
            false => (&SINE_LONG, &SINE_SHORT),
        };

        // Inverse MDCT
        if seq != EIGHT_SHORT_SEQUENCE {
            fft.inverse(coeffs, self.pcm, self.scratch, &ROTATIONS_LONG)?;
        } else {
            // The eight 256-sample windows start 128 samples apart. Their
            // union spans 256 + 7 * 128 = 1152 samples, split equally
            // between this frame and the next. The rest of the long
            // buffer can hold one IMDCT while we accumulate its output.
            let (overlap, tail) = self.pcm.split_at_mut(2 * SHORT_WIN_POINT1);
            let src = &mut tail[..256];
            overlap.fill(0.0);

            for (w, spectrum) in coeffs.as_chunks::<128>().0.iter().enumerate() {
                fft.inverse(spectrum, src, &mut self.scratch[..64], &ROTATIONS_SHORT)?;

                // Only the first rising edge uses the previous shape.
                // Add windows in time order before reusing the temporary.
                if w > 0 {
                    for i in 0..128 {
                        overlap[w * 128 + i] += src[i] * short_win[i];
                        overlap[w * 128 + i + 128] += src[i + 128] * short_win[127 - i];
                    }
                } else {
                    for i in 0..128 {
                        overlap[i] = src[i] * prev_short_win[i];
                        overlap[i + 128] = src[i + 128] * short_win[127 - i];
                    }
                }
            }
        }

        // Combine the previous tail with this frame's rising edge.
        // For consecutive long windows, produce the mirrored pair
        // together. Each pair reads one raw sample from the delay.
        let previous = |i| delay.sample(i, prev_long_win);
        match seq {
            ONLY_LONG_SEQUENCE | LONG_START_SEQUENCE if delay.mirrored => {
                for i in 0..512 {
                    let j = 1023 - i;
                    let old = delay.samples[i];
                    dst[i] = old * prev_long_win[j] + self.pcm[i] * prev_long_win[i];
                    dst[j] = old * prev_long_win[i] + self.pcm[j] * prev_long_win[j];
                }
            }
            ONLY_LONG_SEQUENCE | LONG_START_SEQUENCE => {
                for i in 0..1024 {
                    dst[i] = previous(i) + self.pcm[i] * prev_long_win[i];
                }
            }
            EIGHT_SHORT_SEQUENCE | LONG_STOP_SEQUENCE => {
                // Both short rises start at 448. Eight-short has already
                // applied the windows during accumulation above.
                for (i, sample) in dst[..SHORT_WIN_POINT0].iter_mut().enumerate() {
                    *sample = previous(i);
                }
                if seq == EIGHT_SHORT_SEQUENCE {
                    for (i, dst) in dst.iter_mut().enumerate().skip(SHORT_WIN_POINT0) {
                        *dst = previous(i) + self.pcm[i - SHORT_WIN_POINT0];
                    }
                } else {
                    for i in SHORT_WIN_POINT0..SHORT_WIN_POINT1 {
                        dst[i] = previous(i) + self.pcm[i] * prev_short_win[i - SHORT_WIN_POINT0];
                    }
                    for (i, dst) in dst.iter_mut().enumerate().skip(SHORT_WIN_POINT1) {
                        *dst = previous(i) + self.pcm[i];
                    }
                }
            }
            _ => unreachable!(),
        }

        // A long fall keeps the first of the two mirrored quarters.
        // A short fall keeps only the finished, potentially nonzero
        // prefix. The remaining 448 zeros are implicit.
        delay.mirrored = matches!(seq, ONLY_LONG_SEQUENCE | LONG_STOP_SEQUENCE);
        let tail = &mut delay.samples;
        match seq {
            ONLY_LONG_SEQUENCE | LONG_STOP_SEQUENCE => {
                tail[..512].copy_from_slice(&self.pcm[1024..1536]);
            }
            EIGHT_SHORT_SEQUENCE => {
                tail.copy_from_slice(&self.pcm[SHORT_WIN_POINT1..2 * SHORT_WIN_POINT1]);
            }
            LONG_START_SEQUENCE => {
                tail[..SHORT_WIN_POINT0].copy_from_slice(&self.pcm[1024..1024 + SHORT_WIN_POINT0]);
                for i in SHORT_WIN_POINT0..SHORT_WIN_POINT1 {
                    tail[i] = self.pcm[i + 1024] * short_win[SHORT_WIN_POINT1 - 1 - i];
                }
            }
            _ => unreachable!(),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_codec::Error;

    #[test]
    fn long_falls_match_full_overlap() -> Result<(), TransformError<Error>> {
        // Compare with the full second half before folding. Use a
        // different spectrum on the second call so an overwritten
        // delay cannot masquerade as a correct mirror.
        let mut bins = [0.0; 1024];
        bins[0] = 17.25;
        bins[311] = -23.5;
        bins[1023] = 41.0;
        let mut full = [0.0; 2048];
        let mut work = [Complex::default(); 512];
        imdct_with_scratch(&bins, &mut full, &mut work, &ROTATIONS_LONG, &FFT_ROOTS)
            .map_err(|e| e.map_backend(|never| match never {}))?;
        let mut dsp = Dsp {
            scratch: &mut work,
            pcm: &mut [0.0; 2048],
        };

        for (shape, window) in [(false, &SINE_LONG), (true, &KBD_LONG)] {
            for first in [ONLY_LONG_SEQUENCE, LONG_STOP_SEQUENCE] {
                let mut history = Delay::EMPTY;
                let mut out = [0.0; 1024];
                dsp.synth(
                    &bins,
                    &mut history,
                    first,
                    shape,
                    false,
                    &mut out,
                    &mut Fft::Software,
                )?;

                // The next long rise uses the previous shape, including
                // when the next fall changes to a short window.
                let mut next = bins;
                next[0] = -9.25;
                dsp.synth(
                    &next,
                    &mut history,
                    LONG_START_SEQUENCE,
                    !shape,
                    shape,
                    &mut out,
                    &mut Fft::Software,
                )?;
                for (i, &sample) in out.iter().enumerate() {
                    let old = full[1024 + i] * window[1023 - i];
                    let expected = old + dsp.pcm[i] * window[i];
                    assert_eq!(sample.to_bits(), expected.to_bits(), "sample {i}");
                }

                // A long start has a flat prefix, a falling short
                // window, and 448 implicit zeros.
                let short = if shape { &SINE_SHORT } else { &KBD_SHORT };
                for i in 0..1024 {
                    let expected = match i {
                        0..448 => dsp.pcm[1024 + i],
                        448..576 => dsp.pcm[1024 + i] * short[575 - i],
                        _ => 0.0,
                    };
                    assert_eq!(history.sample(i, window).to_bits(), expected.to_bits());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn short_windows_match_separate_buffers() -> Result<(), TransformError<Error>> {
        assert!(size_of::<Delay>() <= 576 * size_of::<f32>() + 4);

        // Keep all eight transforms live in the reference. Different bins
        // and signs per window expose a misplaced hop or stale scratch.
        let mut coeffs = [0.0; 1024];
        let mut blocks = [[0.0; 256]; 8];
        let mut scratch = [Complex::default(); 512];
        for (w, block) in blocks.iter_mut().enumerate() {
            let bins = &mut coeffs[w * 128..][..128];
            bins[w * 13] = 17.0;
            bins[127 - w] = -9.0;
            let work = &mut scratch[..64];
            imdct_with_scratch(bins, block, work, &ROTATIONS_SHORT, &FFT_ROOTS)
                .map_err(|e| e.map_backend(|never| match never {}))?;
        }

        let mut dsp = Dsp {
            scratch: &mut scratch,
            pcm: &mut [0.0; 2048],
        };
        let mut delay = Delay::EMPTY;
        delay.samples.fill(0.125);
        let mut dst = [0.0; 1024];
        for (prev, now) in [(false, false), (false, true), (true, true), (true, false)] {
            // Place the first block at sample 448 in a full 2048-sample
            // frame. This reference never splits or reuses the workspace.
            let rising = if prev { &KBD_SHORT } else { &SINE_SHORT };
            let window = if now { &KBD_SHORT } else { &SINE_SHORT };
            let mut frame = [0.0; 2048];
            for (w, block) in blocks.iter().enumerate() {
                let start = 448 + w * 128;
                let left = if w == 0 { rising } else { window };
                for i in 0..128 {
                    let a = block[i] * left[i];
                    let b = block[128 + i] * window[127 - i];
                    if w == 0 {
                        frame[start + i] = a;
                        frame[start + 128 + i] = b;
                    } else {
                        frame[start + i] += a;
                        frame[start + 128 + i] += b;
                    }
                }
            }

            let previous = delay.samples;
            dsp.synth(
                &coeffs,
                &mut delay,
                EIGHT_SHORT_SEQUENCE,
                now,
                prev,
                &mut dst,
                &mut Fft::Software,
            )?;
            for i in 0..1024 {
                let expected = if i < 448 {
                    previous[i]
                } else {
                    previous.get(i).copied().unwrap_or(0.0) + frame[i]
                };
                assert_eq!(dst[i].to_bits(), expected.to_bits(), "output {i}");
                let actual = delay.sample(i, &SINE_LONG);
                assert_eq!(actual.to_bits(), frame[1024 + i].to_bits(), "delay {i}");
            }
        }
        Ok(())
    }
}
