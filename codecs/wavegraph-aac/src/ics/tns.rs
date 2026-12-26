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

use wavegraph_codec::{BitReader, Result};

use core::f32::consts;

use crate::common::*;
use crate::ics::IcsInfo;

const TNS_MAX_ORDER: usize = 12;
const TNS_MAX_LONG_BANDS: [usize; 12] = [31, 31, 34, 40, 42, 51, 46, 46, 42, 42, 42, 39];
const TNS_MAX_SHORT_BANDS: [usize; 12] = [9, 9, 10, 14, 14, 14, 14, 14, 14, 14, 14, 14];

#[derive(Copy, Clone)]
struct TnsCoeffs {
    length: usize,
    order: usize,
    direction: bool,
    coef: [f32; TNS_MAX_ORDER + 1],
}

impl TnsCoeffs {
    fn new() -> Self {
        Self {
            length: 0,
            order: 0,
            direction: false,
            coef: [0.0; TNS_MAX_ORDER + 1],
        }
    }

    fn read(
        &mut self,
        bs: &mut BitReader<'_>,
        long_win: bool,
        coef_res: bool,
        max_order: usize,
    ) -> Result<()> {
        self.length = bs.read_bits_leq32(if long_win { 6 } else { 4 })? as usize;
        self.order = bs.read_bits_leq32(if long_win { 5 } else { 3 })? as usize;

        validate!(self.order <= max_order);

        if self.order > 0 {
            self.direction = bs.read_bool()?;

            let coef_compress = bs.read_bool()?;

            // If coef_res is true, then the transmitted resolution of the filter coefficients
            // is 4 bits, otherwise it's 3 (4.6.9.2).
            let mut coef_res_bits = if coef_res { 4 } else { 3 };

            // If true, the most significant bit of the filter coefficient is not transmitted
            // (4.6.9.2).
            if coef_compress {
                coef_res_bits -= 1;
            }

            let sign_mask = 1 << (coef_res_bits - 1);
            let neg_mask = !((1 << coef_res_bits) - 1);

            // Derived from `1 << (coef_res_bits - 1)` before compression.
            let fac_base = if coef_res { 8.0 } else { 4.0 };

            let iqfac = (fac_base - 0.5) / consts::FRAC_PI_2;
            let iqfac_m = (fac_base + 0.5) / consts::FRAC_PI_2;

            let mut tmp: [f32; TNS_MAX_ORDER] = [0.0; TNS_MAX_ORDER];

            for el in tmp[..self.order].iter_mut() {
                let val = bs.read_bits_leq32(coef_res_bits)? as u8;

                // Convert to signed integer.
                let c = f32::from(if (val & sign_mask) != 0 {
                    (val | neg_mask) as i8
                } else {
                    val as i8
                });

                *el = libm::sinf(if c >= 0.0 { c / iqfac } else { c / iqfac_m });
            }

            // Generate LPC coefficients
            let mut b: [f32; TNS_MAX_ORDER + 1] = [0.0; TNS_MAX_ORDER + 1];

            for m in 1..=self.order {
                for i in 1..m {
                    b[i] = self.coef[i - 1] + tmp[m - 1] * self.coef[m - i - 1];
                }

                self.coef[..(m - 1)].copy_from_slice(&b[1..m]);
                self.coef[m - 1] = tmp[m - 1];
            }
        }

        Ok(())
    }
}

#[derive(Copy, Clone)]
pub struct Tns {
    n_filt: [usize; MAX_WINDOWS],
    // In tns_data() the long window has a two-bit filter count.
    // Each of eight short windows has a one-bit count. Only one
    // layout is live, so at most eight filter records are needed.
    coeffs: [TnsCoeffs; MAX_WINDOWS],
}

impl Tns {
    // The long case starts at window zero and can use slots 0..3.
    // For short windows the filter at w owns just slot w, even when
    // several windows share a single group of scale factors.
    fn filters(window: usize, count: usize) -> core::ops::Range<usize> {
        window..window + count
    }

    pub fn read(bs: &mut BitReader<'_>, info: &IcsInfo) -> Result<Option<Self>> {
        let tns_data_present = bs.read_bool()?;

        if !tns_data_present {
            return Ok(None);
        }

        // ISO/IEC 14496-3, table 4.156 limits AAC-LC to twelve taps in
        // long windows and seven in short windows.
        let max_order = if info.long_win { TNS_MAX_ORDER } else { 7 };

        let mut n_filt: [usize; MAX_WINDOWS] = [0; MAX_WINDOWS];
        let mut coeffs = [TnsCoeffs::new(); MAX_WINDOWS];

        for (w, count) in n_filt[..info.num_windows].iter_mut().enumerate() {
            *count = bs.read_bits_leq32(if info.long_win { 2 } else { 1 })? as usize;
            let coef_res = *count != 0 && bs.read_bool()?;
            for filt in &mut coeffs[Self::filters(w, *count)] {
                filt.read(bs, info.long_win, coef_res, max_order)?;
            }
        }

        Ok(Some(Self { n_filt, coeffs }))
    }

    pub fn synth(
        &self,
        info: &IcsInfo,
        bands: &[usize],
        rate_idx: usize,
        coeffs: &mut [f32; 1024],
    ) {
        let tns_max_bands = (if info.long_win {
            TNS_MAX_LONG_BANDS[rate_idx]
        } else {
            TNS_MAX_SHORT_BANDS[rate_idx]
        })
        .min(info.max_sfb);

        for w in 0..info.num_windows {
            let mut bottom = bands.len() - 1;

            for filt in &self.coeffs[Self::filters(w, self.n_filt[w])] {
                let top = bottom;

                bottom = top.saturating_sub(filt.length);

                let order = filt.order;

                if order == 0 {
                    continue;
                }

                let start = w * 128 + bands[bottom.min(tns_max_bands)];
                let end = w * 128 + bands[top.min(tns_max_bands)];

                let lpc = &filt.coef;

                if !filt.direction {
                    for (m, i) in (start..end).enumerate() {
                        for j in 0..order.min(m) {
                            coeffs[i] -= coeffs[i - j - 1] * lpc[j];
                        }
                    }
                } else {
                    for (m, i) in (start..end).rev().enumerate() {
                        for j in 0..order.min(m) {
                            coeffs[i] -= coeffs[i + j + 1] * lpc[j];
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_eight_short_filters() -> Result<()> {
        // Eight short windows in one group, each with a forward filter
        // covering 15 bands. The sole 3-bit coefficient is +1, giving
        // sin(pi / 7). An impulse produces its negative at the next bin.
        let data = [
            0xde, 0x43, 0x79, 0x0d, 0xe4, 0x37, 0x90, 0xde, 0x43, 0x79, 0x0d, 0xe4, 0x37, 0x90,
            0x80,
        ];
        let mut info = IcsInfo::new();
        info.decode(&mut BitReader::new(&[0x4f, 0xfe]))?;
        assert_eq!((info.window_groups, info.num_windows), (1, 8));
        let mut bits = BitReader::new(&data);
        let tns = Tns::read(&mut bits, &info)?.ok_or(wavegraph_codec::Error::UnexpectedEof)?;
        assert_eq!(bits.bits_left(), 7);
        let mut bins = [0.0; 1024];
        for block in bins.as_chunks_mut::<128>().0 {
            block[0] = 1.0;
        }
        tns.synth(&info, &SWB_OFFSET_24K_SHORT, 6, &mut bins);
        for block in bins.as_chunks::<128>().0 {
            assert!((block[1] + 0.433_883_7).abs() < 1e-6);
        }
        assert!(Tns::read(&mut BitReader::new(&data[..14]), &info).is_err());
        Ok(())
    }

    #[test]
    fn three_long_filters_advance_past_zero_orders() -> Result<()> {
        // At 32 kHz the long table has 51 bands. Two order-zero
        // filters skip one and then two bands from the top. The last
        // filter must act on bands 45..48, with no spill into band 48.
        let data = [0xe0, 0x40, 0x10, 0x03, 0x08, 0x40];
        let mut info = IcsInfo::new();
        info.decode(&mut BitReader::new(&[0x0c, 0xc0]))?;
        assert_eq!(info.band_count(), 51);
        let mut bits = BitReader::new(&data);
        let tns = Tns::read(&mut bits, &info)?.ok_or(wavegraph_codec::Error::UnexpectedEof)?;
        assert_eq!(bits.bits_left(), 6);
        let mut bins = [0.0; 1024];
        let start = SWB_OFFSET_32K_LONG[45];
        let end = SWB_OFFSET_32K_LONG[48];
        bins[start] = 1.0;
        bins[end - 1] = 1.0;
        tns.synth(&info, &SWB_OFFSET_32K_LONG, 5, &mut bins);
        assert!((bins[start + 1] + 0.433_883_7).abs() < 1e-6);
        assert_eq!(bins[end], 0.0);
        assert!(Tns::read(&mut BitReader::new(&data[..5]), &info).is_err());
        Ok(())
    }
}
