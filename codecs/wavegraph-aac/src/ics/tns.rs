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

use crate::common::*;
use crate::ics::IcsInfo;
use crate::tables::{TNS_3, TNS_4};

const TNS_MAX_ORDER: usize = 12;
const TNS_MAX_LONG_BANDS: [usize; 12] = [31, 31, 34, 40, 42, 51, 46, 46, 42, 42, 42, 39];
const TNS_MAX_SHORT_BANDS: [usize; 12] = [9, 9, 10, 14, 14, 14, 14, 14, 14, 14, 14, 14];

#[derive(Copy, Clone, Default)]
struct TnsCoeffs {
    length: u8,
    order: u8,
    direction: bool,
    coef: [f32; TNS_MAX_ORDER],
}

impl TnsCoeffs {
    fn read(
        &mut self,
        bs: &mut BitReader<'_>,
        long_win: bool,
        coef_res: bool,
        max_order: usize,
    ) -> Result<()> {
        self.length = bs.read_bits_leq32(if long_win { 6 } else { 4 })? as u8;
        self.order = bs.read_bits_leq32(if long_win { 5 } else { 3 })? as u8;
        let order = usize::from(self.order);
        validate!(order <= max_order);
        if order == 0 {
            return Ok(());
        }

        self.direction = bs.read_bool()?;
        let compressed = bs.read_bool()?;

        // ISO/IEC 14496-3, 4.6.9.2. Compression drops one sign bit
        // but keeps the original quantizer. The narrower signed range
        // occupies the middle half of the full table. Flipping the
        // transmitted sign bit maps two's complement to ascending order.
        let (bits, table): (u32, &[f32]) = match (coef_res, compressed) {
            (false, false) => (3, &TNS_3),
            (false, true) => (2, &TNS_3[2..6]),
            (true, false) => (4, &TNS_4),
            (true, true) => (3, &TNS_4[4..12]),
        };
        let sign = table.len() / 2;

        // Extend an m-tap predictor with reflection coefficient k.
        // Each tap a[i] becomes a[i] + k*a[m-1-i]. Save both old
        // values before writing either end, so no second row is needed.
        // When i == j the two stores give the same center coefficient.
        for m in 0..order {
            let raw = bs.read_bits_leq32(bits)? as usize;
            let k = table[raw ^ sign];
            for i in 0..m.div_ceil(2) {
                let j = m - 1 - i;
                let (a, b) = (self.coef[i], self.coef[j]);
                self.coef[i] = a + k * b;
                self.coef[j] = b + k * a;
            }
            self.coef[m] = k;
        }

        Ok(())
    }
}

#[derive(Copy, Clone)]
pub struct Tns {
    n_filt: [u8; MAX_WINDOWS],
    // In tns_data() the long window has a two-bit filter count.
    // Each of eight short windows has a one-bit count. Only one
    // layout is live, so at most eight filter records are needed.
    coeffs: [TnsCoeffs; MAX_WINDOWS],
}

impl Tns {
    // The long case starts at window zero and can use slots 0..3.
    // For short windows the filter at w owns just slot w, even when
    // several windows share a single group of scale factors.
    fn filters(window: usize, count: u8) -> core::ops::Range<usize> {
        window..window + usize::from(count)
    }

    pub fn read(bs: &mut BitReader<'_>, info: &IcsInfo) -> Result<Option<Self>> {
        let tns_data_present = bs.read_bool()?;

        if !tns_data_present {
            return Ok(None);
        }

        // ISO/IEC 14496-3, table 4.156 limits AAC-LC to twelve taps in
        // long windows and seven in short windows.
        let max_order = if info.long_win { TNS_MAX_ORDER } else { 7 };

        let mut n_filt = [0; MAX_WINDOWS];
        let mut coeffs = [TnsCoeffs::default(); MAX_WINDOWS];

        for (w, count) in n_filt[..info.num_windows].iter_mut().enumerate() {
            *count = bs.read_bits_leq32(if info.long_win { 2 } else { 1 })? as u8;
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

                bottom = top.saturating_sub(usize::from(filt.length));

                let order = usize::from(filt.order);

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
    fn reflection_codes_and_predictors_match_direct_synthesis() -> Result<()> {
        use core::f32::consts::FRAC_PI_2;

        // Exercise all 36 wire codes as the first tap, then rotate
        // through the remaining codes to exercise every predictor order.
        for (high, compressed, width) in [
            (false, false, 3),
            (false, true, 2),
            (true, false, 4),
            (true, true, 3),
        ] {
            let half = if high { 8.0 } else { 4.0 };
            let count = 1_u8 << width;
            for first in 0..count {
                for order in 1..=TNS_MAX_ORDER {
                    // Long filter header, MSB first. Length 1 occupies
                    // six bits, then five for order and two flags.
                    let header = (1_u64 << 7) | ((order as u64) << 2);
                    let mut word = header | u64::from(compressed);
                    let mut expected = [0.0; TNS_MAX_ORDER];
                    for m in 0..order {
                        let raw = (first + m as u8) % count;
                        word = (word << width) | u64::from(raw);

                        // Independent sign extension and the original
                        // inverse quantizer, with a copy of each LPC row.
                        let shift = 8 - width;
                        let c = f32::from(((raw << shift) as i8) >> shift);
                        let scale = if c < 0.0 { half + 0.5 } else { half - 0.5 };
                        let k = libm::sinf(c / (scale / FRAC_PI_2));
                        let old = expected;
                        for i in 0..m {
                            expected[i] = old[i] + k * old[m - 1 - i];
                        }
                        expected[m] = k;
                    }

                    let padding = 64 - 13 - order * width;
                    let data = (word << padding).to_be_bytes();
                    let mut bits = BitReader::new(&data);
                    let mut filter = TnsCoeffs::default();
                    filter.read(&mut bits, true, high, TNS_MAX_ORDER)?;
                    assert_eq!(bits.bits_left(), padding as u64);
                    assert_eq!(filter.coef.map(f32::to_bits), expected.map(f32::to_bits));
                }
            }
        }
        Ok(())
    }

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
