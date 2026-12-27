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

use wavegraph_codec::{BitReader, Result, decode_error};

use crate::common::*;
use crate::dsp;
use crate::ics;

#[derive(Clone)]
pub struct ChannelPair {
    ms_mask_present: u8,
    ms_used: [bool; MAX_GROUP_BANDS],
    ics0: ics::Ics,
    ics1: ics::Ics,
    lcg: [Lcg; 2],
}

impl ChannelPair {
    pub const fn new(bands: GASubbandInfo) -> Self {
        Self {
            ms_mask_present: 0,
            ms_used: [false; MAX_GROUP_BANDS],
            ics0: ics::Ics::new(bands),
            ics1: ics::Ics::new(bands),
            lcg: [const { Lcg::new(0x1f2e3d4c) }; 2], // Match FFmpeg noise initialization.
        }
    }

    fn reset_noise(&mut self) {
        self.lcg = [const { Lcg::new(0x1f2e3d4c) }; 2];
    }

    pub fn reset(&mut self) {
        self.reset_noise();
        self.ics0.reset();
        self.ics1.reset();
    }

    pub fn decode_ga_sce(
        &mut self,
        bs: &mut BitReader<'_>,
        channel: usize,
        coeffs: &mut [f32; 1024],
    ) -> Result<()> {
        let ics = if channel == 0 {
            &mut self.ics0
        } else {
            &mut self.ics1
        };
        ics.decode(bs, &mut self.lcg[channel], false, coeffs)
    }

    pub fn decode_ga_cpe(
        &mut self,
        bs: &mut BitReader<'_>,
        spectra: &mut [[f32; 1024]; 2],
    ) -> Result<()> {
        let common_window = bs.read_bool()?;

        if common_window {
            // Decode the common ICS info block into the first channel.
            // do not call self.ics0.info.decode() as it will skip required validations present in self.ics0.decode_info()
            self.ics0.decode_info(bs)?;

            // Mid-side stereo mask decoding.
            self.ms_mask_present = bs.read_bits_leq32(2)? as u8;

            // The mask shares the channel's group-major layout. Clear
            // every active entry even after a change of window sequence.
            let mask = &mut self.ms_used[..self.ics0.info.band_count()];
            match self.ms_mask_present {
                0 | 2 => mask.fill(self.ms_mask_present == 2),
                1 => {
                    for bit in mask {
                        *bit = bs.read_bool()?;
                    }
                }
                3 => return decode_error("aac: invalid mid-side mask"),
                _ => unreachable!(),
            }

            // Copy the common ICS info decoded in the first channel to the second channel.
            self.ics1.info.copy_from_common(&self.ics0.info);
        }

        let [first, second] = spectra;
        let noise = &mut self.lcg[0];
        self.ics0.decode(bs, noise, common_window, first)?;
        self.ics1.decode(bs, noise, common_window, second)?;

        // Joint-stereo decoding
        if common_window {
            let bands = self.ics0.get_bands();

            let mut g = 0;

            for w in 0..self.ics0.info.num_windows {
                if w > 0 && !self.ics0.info.scale_factor_grouping[w - 1] {
                    g += 1;
                }

                let base = self.ics0.info.band_offset(g);
                for sfb in 0..self.ics0.info.max_sfb {
                    let band = base + sfb;
                    let start = w * 128 + bands[sfb];
                    let end = w * 128 + bands[sfb + 1];

                    if self.ics1.is_intensity(band) {
                        // Intensity stereo
                        // Section 4.6.8.2.3
                        let invert = self.ms_mask_present == 1 && self.ms_used[band];
                        let dir = if self.ics1.get_intensity_dir(band) {
                            1.0
                        } else {
                            -1.0
                        };
                        let factor = if invert { -1.0 } else { 1.0 };

                        let scale = dir * factor * self.ics1.scales[band];

                        let left = &first[start..end];
                        let right = &mut second[start..end];

                        for (l, r) in left.iter().zip(right) {
                            *r = scale * l;
                        }
                    } else if self.ms_used[band] {
                        // With perceptual noise substitution (ISO/IEC 14496-3,
                        // 4.6.13.3), the mask requests a shared noise vector
                        // only when both channels use noise in this band.
                        let noise = (self.ics0.is_noise(band), self.ics1.is_noise(band));
                        let left = &mut first[start..end];
                        let right = &mut second[start..end];
                        match noise {
                            (true, true) => {
                                // For unit-energy noise n and positive band gains
                                // a and b from NORMAL_SCF, L = a * n already exists.
                                // Set R = b * n = (b / a) * L. Keeping both draws
                                // preserves the noise sequence in later bands.
                                let ratio = self.ics1.scales[band] / self.ics0.scales[band];
                                for (l, r) in left.iter().zip(right) {
                                    *r = ratio * l;
                                }
                            }
                            (false, false) => {
                                // Ordinary mid/side stereo.
                                for (m, s) in left.iter_mut().zip(right) {
                                    let tmp = *m - *s;
                                    *m += *s;
                                    *s = tmp;
                                }
                            }
                            // A single noise channel ignores the mask.
                            _ => {}
                        }
                    }
                }
            }
        }

        Ok(())
    }

    pub fn synth_audio<E>(
        &mut self,
        scratch: &mut crate::AacScratch<'_>,
        planes: &mut [&mut [f32]],
        rate_idx: usize,
        fft: &mut dsp::Fft<'_, E>,
    ) -> core::result::Result<(), wavegraph_codec::dsp::TransformError<E>> {
        let mut dsp = dsp::Dsp {
            scratch: scratch.work,
            pcm: scratch.pcm,
        };
        let [left, right] = &mut *scratch.spectra;
        self.ics0
            .synth_channel(&mut dsp, left, rate_idx, planes[0], fft)?;
        if let Some(dst) = planes.get_mut(1) {
            self.ics1
                .synth_channel(&mut dsp, right, rate_idx, dst, fft)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn implicit_mask_with_one_or_two_noise_channels() -> Result<()> {
        // A long window with ms_mask_present = 2. The three bands
        // carry left-only, equal-gain stereo, and right-only noise.
        let data = [
            0x80, 0x6a, 0x4b, 0x44, 0x01, 0x80, 0x04, 0x90, 0x07, 0x45, 0x00, 0x00,
        ];
        let mut pair = ChannelPair::new(GASubbandInfo::find(44_100));
        let mut spectra = [[0.0; 1024]; 2];
        pair.decode_ga_cpe(&mut BitReader::new(&data), &mut spectra)?;
        let left = &spectra[0];
        let right = &spectra[1];
        assert_ne!(left[..4], [0.0; 4]);
        assert_eq!(right[..4], [0.0; 4]);
        assert_ne!(left[4..8], [0.0; 4]);
        assert_eq!(left[4..8], right[4..8]);
        assert_eq!(left[8..12], [0.0; 4]);
        assert_ne!(right[8..12], [0.0; 4]);
        Ok(())
    }

    #[test]
    fn grouped_short_window_noise() -> Result<()> {
        // Two noise bands per window. Grouping 1101111 splits the eight
        // windows into 3 + 5. Mask 10 01 correlates band 0 in the first
        // group and band 1 in the second. Gains 146 and 150 differ by
        // four quarter steps, so the right amplitude is twice the left.
        let data = [
            0xa1, 0x6f, 0x66, 0x4b, 0x56, 0xa8, 0x00, 0x12, 0xda, 0xb5, 0x40, 0x00,
        ];
        let mut pair = ChannelPair::new(GASubbandInfo::find(44_100));
        let mut spectra = [[0.0; 1024]; 2];
        pair.decode_ga_cpe(&mut BitReader::new(&data), &mut spectra)?;

        // At 44.1 kHz the first two short bands each span four bins.
        for w in 0..8 {
            for b in 0..2 {
                let start = w * 128 + b * 4;
                let left = &spectra[0][start..start + 4];
                let right = &spectra[1][start..start + 4];
                // Squared norms should be 1 and 4 regardless of the mask.
                assert!((left.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 1e-5);
                assert!((right.iter().map(|x| x * x).sum::<f32>() - 4.0).abs() < 1e-5);
                let shared = left.iter().zip(right).all(|(&l, &r)| r == 2.0 * l);
                assert_eq!(shared, b == usize::from(w >= 3), "window {w}, band {b}");
            }
        }
        Ok(())
    }

    #[test]
    fn last_band_of_eighth_group() -> Result<()> {
        // A common short window at 24 kHz, with all seven grouping
        // bits clear. Only entry 119 uses mid/side. Its first left
        // codebook-1 tuple is (+1, 0, 0, 0) at unit scale. The right
        // spectrum is zero, so M + S and M - S must both equal one.
        let data = [
            0xa7, 0x80, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x67, 0x03, 0xf2, 0x1f, 0x90, 0xfc, 0x87, 0xe4, 0x3f, 0x21, 0xf9,
            0x0f, 0xc8, 0x7e, 0x04, 0x84, 0x02, 0x70, 0x3f, 0x21, 0xf9, 0x0f, 0xc8, 0x7e, 0x43,
            0xf2, 0x1f, 0x90, 0xfc, 0x87, 0xe4, 0x00,
        ];
        let mut pair = ChannelPair::new(GASubbandInfo::find(24_000));
        let mut bits = BitReader::new(&data);
        let mut spectra = [[0.0; 1024]; 2];
        pair.decode_ga_cpe(&mut bits, &mut spectra)?;
        assert_eq!(bits.bits_left(), 7);
        assert_eq!(pair.ics0.info.band_count(), 120);
        let bin = 7 * 128 + SWB_OFFSET_24K_SHORT[14];
        for channel in &spectra {
            assert_eq!(channel[bin], 1.0);
            assert!(channel[..bin].iter().all(|&x| x == 0.0));
        }

        // At 44.1 kHz only fourteen short bands exist. A count that
        // fits the storage still has to pass the rate-specific check.
        let mut other = ChannelPair::new(GASubbandInfo::find(44_100));
        let mut invalid = BitReader::new(&data);
        assert!(other.decode_ga_cpe(&mut invalid, &mut spectra).is_err());
        Ok(())
    }
}
