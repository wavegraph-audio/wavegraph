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

pub struct Dsp {
    scratch: [Complex<f32>; 512],
    pcm: [f32; 2048],
}

impl Dsp {
    pub const fn new() -> Self {
        Self {
            scratch: [Complex::new(0.0, 0.0); 512],
            pcm: [0.0; 2048],
        }
    }

    #[allow(clippy::cognitive_complexity, clippy::too_many_arguments)]
    pub fn synth<E>(
        &mut self,
        coeffs: &[f32; 1024],
        delay: &mut [f32; 1024],
        seq: u8,
        window_shape: bool,
        prev_window_shape: bool,
        dst: &mut [f32],
        fft: &mut Fft<'_, E>,
    ) -> Result<(), TransformError<E>> {
        let (long_win, short_win) = match window_shape {
            true => (&KBD_LONG, &KBD_SHORT),
            false => (&SINE_LONG, &SINE_SHORT),
        };

        let (prev_long_win, prev_short_win) = match prev_window_shape {
            true => (&KBD_LONG, &KBD_SHORT),
            false => (&SINE_LONG, &SINE_SHORT),
        };

        // Inverse MDCT
        if seq != EIGHT_SHORT_SEQUENCE {
            fft.inverse(coeffs, &mut self.pcm, &mut self.scratch, &ROTATIONS_LONG)?;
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

        // Output new audio samples.
        match seq {
            ONLY_LONG_SEQUENCE | LONG_START_SEQUENCE => {
                for i in 0..1024 {
                    dst[i] = delay[i] + (self.pcm[i] * prev_long_win[i]);
                }
            }
            EIGHT_SHORT_SEQUENCE => {
                dst[..SHORT_WIN_POINT0].copy_from_slice(&delay[..SHORT_WIN_POINT0]);

                for i in SHORT_WIN_POINT0..1024 {
                    dst[i] = delay[i] + self.pcm[i - SHORT_WIN_POINT0];
                }
            }
            LONG_STOP_SEQUENCE => {
                dst[..SHORT_WIN_POINT0].copy_from_slice(&delay[..SHORT_WIN_POINT0]);

                for i in SHORT_WIN_POINT0..SHORT_WIN_POINT1 {
                    dst[i] = delay[i] + self.pcm[i] * prev_short_win[i - SHORT_WIN_POINT0];
                }
                for i in SHORT_WIN_POINT1..1024 {
                    dst[i] = delay[i] + self.pcm[i];
                }
            }
            _ => unreachable!(),
        };

        // Save delay for overlap.
        match seq {
            ONLY_LONG_SEQUENCE | LONG_STOP_SEQUENCE => {
                for i in 0..1024 {
                    delay[i] = self.pcm[i + 1024] * long_win[1023 - i];
                }
            }
            EIGHT_SHORT_SEQUENCE => {
                // The second half was windowed with the first.
                delay[..SHORT_WIN_POINT1]
                    .copy_from_slice(&self.pcm[SHORT_WIN_POINT1..2 * SHORT_WIN_POINT1]);
                delay[SHORT_WIN_POINT1..].fill(0.0);
            }
            LONG_START_SEQUENCE => {
                delay[..SHORT_WIN_POINT0].copy_from_slice(&self.pcm[1024..1024 + SHORT_WIN_POINT0]);

                for i in SHORT_WIN_POINT0..SHORT_WIN_POINT1 {
                    delay[i] = self.pcm[i + 1024] * short_win[127 - (i - SHORT_WIN_POINT0)];
                }

                delay[SHORT_WIN_POINT1..].fill(0.0);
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
    fn short_windows_match_separate_buffers() -> Result<(), TransformError<Error>> {
        // Only a 512-point complex FFT and one long output fit this budget.
        assert_eq!(size_of::<Dsp>(), (512 * 2 + 2048) * size_of::<f32>());

        // Keep all eight transforms live in the reference. Different bins
        // and signs per window expose a misplaced hop or stale scratch.
        let mut coeffs = [0.0; 1024];
        let mut blocks = [[0.0; 256]; 8];
        let mut scratch = [Complex::default(); 64];
        for (w, block) in blocks.iter_mut().enumerate() {
            let bins = &mut coeffs[w * 128..][..128];
            bins[w * 13] = 17.0;
            bins[127 - w] = -9.0;
            imdct_with_scratch(bins, block, &mut scratch, &ROTATIONS_SHORT, &FFT_ROOTS)
                .map_err(|e| e.map_backend(|never| match never {}))?;
        }

        let mut dsp = Dsp::new();
        let mut delay = [0.125; 1024];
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

            let previous = delay;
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
                    previous[i] + frame[i]
                };
                assert_eq!(dst[i].to_bits(), expected.to_bits(), "output {i}");
                assert_eq!(delay[i].to_bits(), frame[1024 + i].to_bits(), "delay {i}");
            }
        }
        Ok(())
    }
}
