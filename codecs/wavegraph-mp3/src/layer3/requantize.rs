// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use wavegraph_codec::{BitReader, POW43, Result};

use crate::common::FrameHeader;

use super::{GranuleChannel, codebooks, common::*};

use core::cmp::min;

/// Recover |q|^(4/3) before applying the band gain (ISO/IEC 11172-3, 2.4.3.4).
#[cfg(not(feature = "compact-pow43"))]
#[inline]
fn magnitude(q: usize) -> f32 {
    POW43[q]
}

/// Keep the common magnitudes exact and interpolate only large Huffman escapes.
#[cfg(feature = "compact-pow43")]
#[inline]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_precision_loss,
    reason = "An escape fits in 14 bits. Its reduced index is in 32..=255."
)]
fn magnitude(q: usize) -> f32 {
    // Copy just the prefix at compile time. AAC and the default MP3 decoder
    // can still use the full table, but this path has no runtime reference to it.
    static SMALL: [f32; 257] = *POW43.first_chunk().expect("257 magnitudes");
    if q <= 256 {
        return SMALL[q];
    }

    // For f(x) = x^(4/3), f(8x) = 16f(x) and f(64x) = 256f(x).
    // Reduce q to x in [32, 256) before interpolating. The largest
    // escape is 15 + (2^13 - 1) = 8206, so two ranges suffice.
    // The high bits select i = floor(x). The remaining bits give the
    // fraction t = x - i exactly, since each divisor is a power of two.
    let (i, t, scale) = if q < 2048 {
        (q >> 3, (q & 7) as f32 * 0.125, 16.0)
    } else {
        (q >> 6, (q & 63) as f32 * 0.015625, 256.0)
    };

    // At x = i + t the chord from b = f(i) to c = f(i+1) lies above
    // the convex curve. Match a = f(i-1) as well by adding K*t*(t-1),
    // which vanishes at both endpoints. At t = -1 we need
    // 2b - c + 2K = a, hence 2K = (c-b) - (b-a).
    let [a, b, c] = *SMALL[i - 1..].first_chunk::<3>().expect("three knots");
    let slope = c - b;
    let curvature = 0.5 * (slope - (b - a));
    (b + t * (slope + (t - 1.0) * curvature)) * scale
}

#[test]
fn every_huffman_magnitude() {
    for q in 0_u16..=8206 {
        let i = usize::from(q);
        let value = magnitude(i);
        if i <= 256 || !cfg!(feature = "compact-pow43") {
            assert_eq!(value.to_bits(), POW43[i].to_bits());
        } else {
            // Check the actual binary32 result against a double-precision
            // power, including rounding of the knots and the interpolation.
            let reference = libm::pow(f64::from(q), 4.0 / 3.0);
            let error = (f64::from(value) / reference - 1.0).abs();
            assert!(error < 1.0e-6, "q = {q}, relative error = {error}");
        }
    }
}

/// Both partitions supply a separate sign bit for each nonzero magnitude.
/// The positive binary32 representation has bit 31 clear, so setting it
/// directly preserves every exponent and mantissa bit of the lookup value.
#[inline]
fn signed(magnitude: f32, sign: u32) -> f32 {
    f32::from_bits(magnitude.to_bits() | (sign << 31))
}

/// Zero a sample buffer.
#[inline(always)]
pub(super) fn zero(buf: &mut [f32; 576]) {
    buf.fill(0.0);
}

/// Reads the Huffman coded spectral samples for a given channel in a granule from a `BitStream`
/// into a provided sample buffer. Returns the number of decoded samples (the starting index of the
/// rzero partition).
///
/// Note, each spectral sample is raised to the (4/3)-rd power. This is not actually part of the
/// Huffman decoding process, but, by converting the integer sample to floating point here we don't
/// need to do pointless casting or use an extra buffer.
pub(super) fn read_huffman_samples(
    bs: &mut BitReader<'_>,
    channel: &GranuleChannel,
    part3_bits: u32,
    buf: &mut [f32; 576],
) -> Result<usize> {
    // If there are no Huffman code bits, zero all samples and return immediately.
    if part3_bits == 0 {
        buf.fill(0.0);
        return Ok(0);
    }

    let mut bits_read = 0;
    let mut i = 0;

    // There are two samples per big_value, therefore multiply big_values by 2 to get number of
    // samples in the big_value partition.
    let big_values_len = 2 * channel.big_values as usize;

    // There are up-to 3 regions in the big_value partition. Determine the sample index denoting the
    // end of each region (non-inclusive). Clamp to the end of the big_values partition.
    let regions: [usize; 3] = [
        min(channel.region1_start, big_values_len),
        min(channel.region2_start, big_values_len),
        min(576, big_values_len),
    ];

    // Iterate over each region in big_values.
    for (region_idx, region_end) in regions.iter().enumerate() {
        // Select the Huffman table based on the region's table select value.
        let table_select = channel.table_select[region_idx] as usize;

        // Tables 0..16 are all unique, while tables 16..24 and 24..32 each use one table but
        // differ in the number of linbits to use.
        let codebook = match table_select {
            0..=15 => codebooks::PAIRS[table_select],
            16..=23 => codebooks::PAIRS[16],
            24..=31 => codebooks::PAIRS[17],
            _ => unreachable!(),
        };

        let linbits = codebooks::CODEBOOK_LINBITS[table_select];

        // If the table for a region is empty, fill the region with zeros and move on to the next
        // region.
        if codebook.is_empty() {
            while i < *region_end {
                buf[i] = 0.0;
                i += 1;
                buf[i] = 0.0;
                i += 1;
            }
            continue;
        }

        // Otherwise, read the big_values.
        while i < *region_end && bits_read < part3_bits {
            // Decode the next Huffman code.
            let (value, code_len) = codebook.read(bs)?;
            bits_read += code_len;

            // In the big_values partition, each Huffman code decodes to two sample, x and y. Each
            // sample being 4-bits long.
            let mut x = (value >> 4) as usize;
            let mut y = (value & 0xf) as usize;

            // If the first sample, x, is not 0, further process it.
            if x > 0 {
                // If x is saturated (it is at the maximum possible value), and the table specifies
                // linbits, then read linbits more bits and add it to the sample.
                if x == 15 && linbits > 0 {
                    x += bs.read_bits_leq32(linbits)? as usize;
                    bits_read += linbits;
                }

                // The next bit is the sign bit. If the sign bit is 1, then the sample should be
                // negative. The value of the sample is raised to the (4/3) power.
                buf[i] = signed(magnitude(x), bs.read_bit()?);
                bits_read += 1;
            } else {
                buf[i] = 0.0;
            }

            i += 1;

            // Likewise, repeat the previous two steps for the second sample, y.
            if y > 0 {
                if y == 15 && linbits > 0 {
                    y += bs.read_bits_leq32(linbits)? as usize;
                    bits_read += linbits;
                }

                buf[i] = signed(magnitude(y), bs.read_bit()?);
                bits_read += 1;
            } else {
                buf[i] = 0.0;
            }

            i += 1;
        }
    }

    let count1_codebook = codebooks::QUADS[usize::from(channel.count1table_select)];

    // Read the count1 partition.
    while i <= 572 && bits_read < part3_bits {
        // In the count1 partition, each Huffman code decodes to 4 samples: v, w, x, and y.
        // Each sample is 1-bit long (1 or 0).
        //
        // For each 1-bit sample, if it is 0, then the dequantized sample value is 0 as well. If
        // the 1-bit sample is 1, then a sign bit is read. The dequantized sample is then either
        // +/-1.0 depending on the sign bit.

        // Decode the next Huffman code.
        let (value, code_len) = count1_codebook.read(bs)?;
        bits_read += code_len;

        // The first 4 bits indicate if a sample if 0 or 1. Count the number of samples with a
        // non-zero value.
        let num_ones = (value & 0xf).count_ones();

        // Read the sign bits for each non-zero sample in a single read.
        let mut signs = bs.read_bits_leq32(num_ones)?;
        bits_read += num_ones;

        // Unpack the samples.
        if value & 0x1 != 0 {
            buf[i + 3] = signed(1.0, signs & 1);
            signs >>= 1;
        } else {
            buf[i + 3] = 0.0;
        }

        if value & 0x2 != 0 {
            buf[i + 2] = signed(1.0, signs & 1);
            signs >>= 1;
        } else {
            buf[i + 2] = 0.0;
        }

        if value & 0x4 != 0 {
            buf[i + 1] = signed(1.0, signs & 1);
            signs >>= 1;
        } else {
            buf[i + 1] = 0.0;
        }

        if value & 0x8 != 0 {
            buf[i] = signed(1.0, signs & 1);
        } else {
            buf[i] = 0.0;
        }

        i += 4;
    }

    // Ignore any extra "stuffing" bits.
    if bits_read < part3_bits {
        bs.ignore_bits(part3_bits - bits_read)?;
    }
    // Padding can begin a final quad that ends beyond the declared boundary.
    // Discard it. The next channel starts at its own declared bit offset.
    else if bits_read > part3_bits && i > big_values_len {
        i -= 4;
    }

    // The final partition after the count1 partition is the rzero partition. Samples in this
    // partition are all 0.
    buf[i..].fill(0.0);

    Ok(i)
}

/// Evaluate the Layer III requantization gain 2^(e/4) for integral e.
///
/// ISO/IEC 11172-3, section 2.4.3.4, expresses the gain in terms of
/// global gain G, subblock gain u, scale factor s, and pre-emphasis h.
/// In quarter steps, e = G - 210 - 8u - k(s+h), where k is 2 or 4.
/// G fits eight bits, s fits five, and either u = 0 and h <= 3 (long)
/// or u <= 7 and h = 0 (short). Thus -390 <= e <= 45.
#[inline]
fn quarter_gain(e: i32) -> f32 {
    // Arithmetic right shift splits even negative e into e = 4q + r
    // with 0 <= r < 4. Scaling the rounded 2^(r/4) by 2^q is exact:
    // q in -98..=11 always leaves the binary32 exponent normalized.
    let bits = super::tables::QUARTER_BITS[(e.cast_unsigned() & 3) as usize];
    f32::from_bits(bits.wrapping_add((e >> 2).cast_unsigned() << 23))
}

#[test]
#[allow(
    clippy::cast_possible_truncation,
    reason = "The reference decoder rounds its binary64 result to binary32."
)]
fn all_quarter_gains_match_reference() {
    for e in -390..=45 {
        let expected = libm::pow(2.0, 0.25 * f64::from(e)) as f32;
        assert_eq!(quarter_gain(e).to_bits(), expected.to_bits());
    }
}

/// Requantize long block samples in `buf`.
fn requantize_long(channel: &GranuleChannel, bands: &[usize], buf: &mut [f32; 576]) {
    // For long blocks dequantization and scaling is governed by the following equation:
    //
    //                     xr(i) = s(i)^(4/3) * 2^(0.25*A) * 2^(-B)
    // where:
    //       s(i) is the decoded Huffman sample
    //      xr(i) is the dequantized sample
    // and:
    //      A = global_gain[gr] - 210
    //      B = scalefac_multiplier * (scalefacs[gr][ch][sfb] + (preflag[gr] * pretab[sfb]))
    //
    // Note: The samples in buf are the result of s(i)^(4/3) for each sample i.
    debug_assert!(bands.len() <= 23);

    // The preemphasis table is from table B.6 in ISO/IEC 11172-3.
    const PRE_EMPHASIS: [u8; 22] = [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0,
    ];

    // Calculate A, it is constant for the entire requantization.
    let a = i32::from(channel.global_gain) - 210;

    let scalefac_shift = if channel.scalefac_scale { 2 } else { 1 };

    // Requantize each scale-factor band in buf.
    for (i, (start, end)) in bands.iter().zip(&bands[1..]).enumerate() {
        // Do not requantize bands starting after the rzero sample since all samples from there on
        // are 0.
        if *start >= channel.rzero {
            break;
        }

        // Lookup the pre-emphasis amount if required.
        let pre_emphasis = if channel.preflag { PRE_EMPHASIS[i] } else { 0 };

        // Calculate B.
        let b = i32::from((channel.scalefacs[i] + pre_emphasis) << scalefac_shift);

        // Both gains are expressed in quarter powers of two.
        let pow2ab = quarter_gain(a - b);

        // Calculate the ending sample index for the scale-factor band, clamping it to the length of
        // the sample buffer.
        let band_end = min(*end, channel.rzero);

        // The sample buffer contains s(i)^(4/3), now multiply in 2^(0.25*A) * 2^(-B) to get xr(i).
        for sample in &mut buf[*start..band_end] {
            *sample *= pow2ab;
        }
    }
}

/// Requantize short block samples in `buf` starting at scale-factor band `sfb_init`.
fn requantize_short(
    channel: &GranuleChannel,
    bands: &[usize],
    switch: usize,
    buf: &mut [f32; 576],
) {
    // For short blocks dequantization and scaling is governed by the following equation:
    //
    //                     xr(i) = s(i)^(4/3) * 2^(0.25*A) * 2^(-B)
    // where:
    //       s(i) is the decoded Huffman sample
    //      xr(i) is the dequantized sample
    // and:
    //      A = global_gain[gr] - 210 - (8 * subblock_gain[gr][win])
    //      B = scalefac_multiplier * scalefacs[gr][ch][sfb][win]
    //
    // Note: The samples in buf are the result of s(i)^(4/3) for each sample i.
    debug_assert!(bands.len() <= 40);

    // Calculate the window-independent part of A: global_gain[gr] - 210.
    let gain = i32::from(channel.global_gain) - 210;

    // Calculate A for each window.
    let a = [
        gain - 8 * i32::from(channel.subblock_gain[0]),
        gain - 8 * i32::from(channel.subblock_gain[1]),
        gain - 8 * i32::from(channel.subblock_gain[2]),
    ];

    // Likewise, the scalefac_multiplier is constant for the granule. The actual scale is multiplied
    // by 4 to combine the two pow2 operations into one by adding the exponents. The sum of the
    // exponent is multiplied by 0.25 so B must be multiplied by 4 to counter the quartering. A
    // bitshift operation is used for the actual multiplication, so scalefac_multiplier is named
    // scalefac_shift in this case.
    let scalefac_shift = if channel.scalefac_scale { 2 } else { 1 };

    for (i, (start, end)) in bands.iter().zip(&bands[1..]).enumerate() {
        // Do not requantize bands starting after the rzero sample since all samples from there on
        // are 0.
        if *start >= channel.rzero {
            break;
        }

        // Calculate B.
        let b = i32::from(channel.scalefacs[switch + i] << scalefac_shift);

        // Each successive group of three bands visits all three short windows.
        let pow2ab = quarter_gain(a[i % 3] - b);

        // Clamp the ending sample index to the rzero sample index. Since samples starting from
        // rzero are 0, there is no point in requantizing them.
        let win_end = min(*end, channel.rzero);

        // The sample buffer contains s(i)^(4/3), now multiply in 2^(0.25*A) * 2^(-B) to get
        // xr(i).
        for sample in &mut buf[*start..win_end] {
            *sample *= pow2ab;
        }
    }
}

/// Requantize samples in `buf` regardless of block type.
pub(super) fn requantize(header: &FrameHeader, channel: &GranuleChannel, buf: &mut [f32; 576]) {
    match channel.block_type {
        BlockType::Short { is_mixed: false } => {
            requantize_short(channel, &SFB_SHORT_BANDS[header.sample_rate_idx], 0, buf);
        }
        BlockType::Short { is_mixed: true } => {
            // A mixed block is a combination of a long block and short blocks. The first few scale
            // factor bands, and thus samples, belong to a single long block, while the remaining
            // bands and samples belong to short blocks. Therefore, requantization for mixed blocks
            // can be decomposed into short and long block requantizations.
            //
            // As per ISO/IEC 11172-3, the short scale factor band at which the long block ends and
            // the short blocks begin is denoted by switch_point_s.
            let bands = SFB_MIXED_BANDS[header.sample_rate_idx];
            let switch = SFB_MIXED_SWITCH_POINT[header.sample_rate_idx];

            requantize_long(channel, &bands[..=switch], buf);
            requantize_short(channel, &bands[switch..], switch, buf);
        }
        _ => {
            requantize_long(channel, &SFB_LONG_BANDS[header.sample_rate_idx], buf);
        }
    }
}
