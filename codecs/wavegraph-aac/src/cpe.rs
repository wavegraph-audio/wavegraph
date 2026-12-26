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

    pub fn decode_ga_sce(&mut self, bs: &mut BitReader<'_>, channel: usize) -> Result<()> {
        let ics = if channel == 0 {
            &mut self.ics0
        } else {
            &mut self.ics1
        };
        ics.decode(bs, &mut self.lcg[channel], false)?;
        Ok(())
    }

    pub fn decode_ga_cpe(&mut self, bs: &mut BitReader<'_>) -> Result<()> {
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

        self.ics0.decode(bs, &mut self.lcg[0], common_window)?;
        self.ics1.decode(bs, &mut self.lcg[0], common_window)?;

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

                        let left = &self.ics0.coeffs[start..end];
                        let right = &mut self.ics1.coeffs[start..end];

                        for (l, r) in left.iter().zip(right) {
                            *r = scale * l;
                        }
                    } else if self.ics0.is_noise(band) || self.ics1.is_noise(band) {
                        // Perceptual noise substitution, do not do joint-stereo decoding.
                        // Section 4.6.13.3
                    } else if self.ms_used[band] {
                        // Mid-side stereo.
                        let mid = &mut self.ics0.coeffs[start..end];
                        let side = &mut self.ics1.coeffs[start..end];

                        for (m, s) in mid.iter_mut().zip(side) {
                            let tmp = *m - *s;
                            *m += *s;
                            *s = tmp;
                        }
                    }
                }
            }
        }

        Ok(())
    }

    pub fn synth_audio(
        &mut self,
        dsp: &mut dsp::Dsp,
        planes: &mut [&mut [f32]],
        rate_idx: usize,
        fft: &mut dsp::Fft<'_>,
    ) -> Result<()> {
        self.ics0.synth_channel(dsp, rate_idx, planes[0], fft)?;
        if let Some(right) = planes.get_mut(1) {
            self.ics1.synth_channel(dsp, rate_idx, right, fft)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        pair.decode_ga_cpe(&mut bits)?;
        assert_eq!(bits.bits_left(), 7);
        assert_eq!(pair.ics0.info.band_count(), 120);
        let bin = 7 * 128 + SWB_OFFSET_24K_SHORT[14];
        for channel in [&pair.ics0, &pair.ics1] {
            assert_eq!(channel.coeffs[bin], 1.0);
            assert!(channel.coeffs[..bin].iter().all(|&x| x == 0.0));
        }

        // At 44.1 kHz only fourteen short bands exist. A count that
        // fits the storage still has to pass the rate-specific check.
        let mut other = ChannelPair::new(GASubbandInfo::find(44_100));
        assert!(other.decode_ga_cpe(&mut BitReader::new(&data)).is_err());
        Ok(())
    }
}
