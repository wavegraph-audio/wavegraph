// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Each FLAC subframe represents one independent channel or one component
//! of a stereo pair. Reconstruct its samples from residuals in place before
//! undoing stereo decorrelation and aligning PCM to the high bits.

use crate::{
    Crc16Ansi, FlacStreamInfo,
    frame::{self, ChannelAssignment},
};
use core::num::Wrapping;
use wavegraph_codec::{AudioSpec, BitReader, Error, Result, decode_error, unsupported_error};

#[cfg(test)]
mod tests;

// Signed reconstruction in a 32-bit plane retains the low word. Applying
// this reduction before addition or subtraction preserves the low 32 bits
// of the result. For shifted predictions, reduce only *after* the shift.
#[inline]
#[allow(clippy::cast_possible_truncation, reason = "Reduction modulo 2^32")]
fn low_word(value: i64) -> i32 {
    value as i32
}

/// Decode one complete FLAC frame at a time. The caller owns the input and
/// all PCM planes. Each frame provides its own predictor history.
#[derive(Debug, Clone, Copy)]
pub struct FlacFrameDecoder {
    rate: u32,
    max_frames: u16,
    channels: u8,
    bits_per_sample: u8,
}

impl FlacFrameDecoder {
    /// Configure the stream parameters inherited by individual frames.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid STREAMINFO fields.
    pub fn try_new(info: &FlacStreamInfo) -> Result<Self> {
        let (channels, bits_per_sample) = info.validate()?;
        Ok(Self {
            rate: info.sample_rate,
            max_frames: info.block_len_max,
            channels,
            bits_per_sample,
        })
    }

    /// The stream's native sample rate and channel count.
    #[must_use]
    pub const fn spec(&self) -> AudioSpec {
        AudioSpec {
            rate: self.rate,
            channels: self.channels as usize,
        }
    }

    /// Reset for a seek. FLAC has no predictor state between frames.
    pub const fn reset(&mut self) {}

    /// Decode a complete frame, including both checksums. Return the number
    /// of samples written per channel, left-aligned in signed 32-bit words.
    /// Each plane must have room for the block declared by this frame.
    ///
    /// # Errors
    ///
    /// A capacity error leaves all planes unmodified. Discard the output on
    /// other errors, including truncation or a format or checksum mismatch.
    pub fn decode_into(&mut self, frame: &[u8], output: &mut [&mut [i32]]) -> Result<usize> {
        let (data, _) = frame.split_last_chunk::<2>().ok_or(Error::UnexpectedEof)?;
        let mut crc = Crc16Ansi::new(0);
        crc.process_buf_bytes(frame);
        if crc.crc() != 0 {
            return decode_error("flac: invalid frame checksum");
        }

        let (header, payload) = frame::parse(data)?;
        let channels = usize::from(self.channels);
        let bps = u32::from(self.bits_per_sample);
        if !header.matches(self.rate, bps, channels, self.max_frames) {
            return decode_error("flac: frame disagrees with STREAMINFO");
        }

        // Check every capacity before writing, so short planes are retryable.
        // Reborrow each prefix in place instead of copying eight slice pairs.
        let frames = usize::from(header.block_num_samples);
        let planes = output
            .get_mut(..channels)
            .filter(|planes| planes.iter().all(|p| p.len() >= frames))
            .ok_or(Error::LimitError("flac: insufficient output space"))?;

        // Subframes are contiguous at bit granularity. Only the last
        // one can end with zero padding to the next byte boundary.
        let mut bs = FrameBits::new(payload);
        self.read_channels(&mut bs, &header.channel_assignment, frames, planes)?;
        let padding = u32::try_from(bs.bits.bits_left()).unwrap_or(u32::MAX);
        if padding > 7 || bs.bits.read_bits_leq32(padding)? != 0 {
            return decode_error("flac: invalid frame padding or length");
        }
        for plane in planes {
            samples_shl(32u32.saturating_sub(bps), &mut plane[..frames]);
        }
        Ok(frames)
    }

    fn read_channels(
        &self,
        bs: &mut FrameBits<'_>,
        assignment: &ChannelAssignment,
        frames: usize,
        planes: &mut [&mut [i32]],
    ) -> Result<()> {
        let bps = u32::from(self.bits_per_sample);
        if matches!(assignment, ChannelAssignment::Independent(_)) {
            for plane in planes {
                read_subframe(bs, bps, &mut plane[..frames])?;
            }
            return Ok(());
        }
        let [first, second] = planes else {
            return decode_error("flac: invalid stereo channel assignment");
        };
        let first = &mut first[..frames];
        let second = &mut second[..frames];
        match assignment {
            ChannelAssignment::LeftSide => {
                read_subframe(bs, bps, first)?;
                read_side(bs, bps, second, |i, side| {
                    first[i].wrapping_sub(low_word(side))
                })?;
            }
            ChannelAssignment::MidSide => {
                read_subframe(bs, bps, first)?;
                read_side(bs, bps, second, |i, side| {
                    // With S = L - R, the encoded mid is floor((L + R) / 2) = R + floor(S / 2).
                    // An arithmetic shift rounds negative odd values down. Halve the full
                    // 33-bit side before narrowing, then recover both samples modulo 2^32.
                    let right = first[i].wrapping_sub(low_word(side >> 1));
                    first[i] = right.wrapping_add(low_word(side));
                    right
                })?;
            }
            ChannelAssignment::RightSide => {
                // R + (L - R) fits in the original signed sample width. Taking both terms
                // modulo 2^32 gives the exact left channel even when the side used 33 bits.
                read_side(bs, bps, first, |_, side| low_word(side))?;
                read_subframe(bs, bps, second)?;
                for (side, right) in first.iter_mut().zip(second) {
                    *side = side.wrapping_add(*right);
                }
            }
            ChannelAssignment::Independent(_) => unreachable!(),
        }
        Ok(())
    }
}

#[derive(Debug)]
enum SubFrameType {
    Constant,
    Verbatim,
    FixedLinear(u32),
    Linear(u32),
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "The order occupies five bits and the wasted-bit count is capped at 33."
)]
fn subframe_header(bs: &mut BitReader<'_>, frame_bps: u32) -> Result<(SubFrameType, u32)> {
    // The FLAC subframe header (RFC 9639) starts with one zero bit,
    // six type bits, and a wasted-bits flag. Read the whole octet
    // together even if the previous channel ended mid-byte.
    let header = bs.read_bits_leq32(8)?;
    if header & 0x80 != 0 {
        return decode_error("flac: subframe padding is not 0");
    }

    let subframe_type = match header >> 1 {
        0x00 => SubFrameType::Constant,
        0x01 => SubFrameType::Verbatim,
        kind @ 0x08..=0x0c => SubFrameType::FixedLinear(kind - 0x08),
        kind @ 0x20..=0x3f => SubFrameType::Linear(kind - 0x20 + 1),
        _ => return decode_error("flac: subframe type set to reserved value"),
    };

    // If all samples end in zero bits, FLAC can omit these "wasted" bits.
    // A set flag introduces a unary count of the omitted bits minus one.
    let dropped_bps = if header & 1 != 0 {
        bs.read_unary_zeros_capped(frame_bps)? + 1
    } else {
        0
    };
    if dropped_bps >= frame_bps {
        return decode_error("flac: too many wasted bits in subframe");
    }

    Ok((subframe_type, frame_bps - dropped_bps))
}

fn read_subframe(bs: &mut FrameBits<'_>, frame_bps: u32, buf: &mut [i32]) -> Result<()> {
    let (kind, width) = subframe_header(&mut bs.bits, frame_bps)?;
    decode_subframe(bs, kind, width, buf)?;
    samples_shl(frame_bps.abs_diff(width), buf);
    Ok(())
}

fn decode_subframe(
    bs: &mut FrameBits<'_>,
    subframe_type: SubFrameType,
    bps: u32,
    buf: &mut [i32],
) -> Result<()> {
    match subframe_type {
        SubFrameType::Constant => decode_constant(&mut bs.bits, bps, buf),
        SubFrameType::Verbatim => decode_verbatim(&mut bs.bits, bps, buf),
        SubFrameType::FixedLinear(order) => decode_fixed_linear(bs, bps, order, buf),
        SubFrameType::Linear(order) => decode_linear(bs, bps, order, buf),
    }
}

#[inline(always)]
fn samples_shl(shift: u32, buf: &mut [i32]) {
    if shift > 0 {
        for sample in buf.iter_mut() {
            *sample = sample.wrapping_shl(shift);
        }
    }
}

fn decode_constant(bs: &mut BitReader<'_>, bps: u32, buf: &mut [i32]) -> Result<()> {
    buf.fill(bs.read_bits_leq32_signed(bps)?);
    Ok(())
}

fn decode_verbatim(bs: &mut BitReader<'_>, bps: u32, buf: &mut [i32]) -> Result<()> {
    for sample in buf.iter_mut() {
        *sample = bs.read_bits_leq32_signed(bps)?;
    }

    Ok(())
}

fn decode_fixed_linear(
    bs: &mut FrameBits<'_>,
    bps: u32,
    order: u32,
    buf: &mut [i32],
) -> Result<()> {
    if order as usize > buf.len() {
        return decode_error("flac: fixed predictor order is greater than the block size");
    }

    // The first `order` samples are encoded verbatim to warm-up the LPC decoder.
    decode_verbatim(&mut bs.bits, bps, &mut buf[..order as usize])?;

    // Decode the residuals for the predicted samples.
    decode_residual(bs, order, buf)?;

    // Integrate the differences starting from the warm-up samples.
    fixed_predict(order, buf);

    Ok(())
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "The coded order and each specialization N are in 1..=32."
)]
fn decode_linear(bs: &mut FrameBits<'_>, bps: u32, order: u32, buf: &mut [i32]) -> Result<()> {
    if order as usize > buf.len() {
        return decode_error("flac: predictor order is greater than the block size");
    }

    // The order of the Linear Predictor should be between 1 and 32.
    debug_assert!(order > 0 && order <= 32);

    // The first `order` samples are encoded verbatim to warm-up the LPC decoder.
    decode_verbatim(&mut bs.bits, bps, &mut buf[0..order as usize])?;

    let mut qlp_coeffs = [0; 32];
    let qlp_coeff_shift = read_coefficients(&mut bs.bits, &mut qlp_coeffs[32 - order as usize..])?;
    decode_residual(bs, order, buf)?;

    // Helper function to dispatch to a predictor with a maximum order of N.
    #[inline(always)]
    fn lpc<const N: usize>(order: u32, coeffs: &[i32; 32], coeff_shift: u32, buf: &mut [i32]) {
        let taps = coeffs.last_chunk::<N>().expect("at most 32 LPC taps");
        lpc_predict(order as usize, taps, coeff_shift, buf);
    }

    // Pick the best length linear predictor to use based on the order. Most FLAC streams use
    // the subset format and have an order <= 12. Therefore, for orders <= 12, dispatch to
    // predictors that roughly match the order. If a predictor is too long for a given order,
    // then there will be wasted computations. On the other hand, it is not worth the code bloat
    // to specialize for every order <= 12.
    match order {
        0..=4 => lpc::<4>(order, &qlp_coeffs, qlp_coeff_shift, buf),
        5..=6 => lpc::<6>(order, &qlp_coeffs, qlp_coeff_shift, buf),
        7..=8 => lpc::<8>(order, &qlp_coeffs, qlp_coeff_shift, buf),
        9..=10 => lpc::<10>(order, &qlp_coeffs, qlp_coeff_shift, buf),
        11..=12 => lpc::<12>(order, &qlp_coeffs, qlp_coeff_shift, buf),
        _ => lpc::<32>(order, &qlp_coeffs, qlp_coeff_shift, buf),
    };
    Ok(())
}

/// Coefficients are returned in chronological order, oldest history sample first.
fn read_coefficients(bs: &mut BitReader<'_>, coeffs: &mut [i32]) -> Result<u32> {
    let precision = bs.read_bits_leq32(4)?.wrapping_add(1);
    if precision > 15 {
        return decode_error("flac: qlp precision set to reserved value");
    }
    let shift = bs.read_bits_leq32_signed(5)?;
    if shift < 0 {
        return unsupported_error("flac: lpc shifts less than 0 are not supported");
    }
    for c in coeffs.iter_mut().rev() {
        *c = bs.read_bits_leq32_signed(precision)?;
    }
    Ok(shift.cast_unsigned())
}

// Restore stereo directly into the output planes. A 32-bit source
// may need one extra sign bit for the difference L - R.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "4 <= bps <= 32, width <= bps + 1."
)]
fn read_side(
    bs: &mut FrameBits<'_>,
    bps: u32,
    buf: &mut [i32],
    mut restore: impl FnMut(usize, i64) -> i32,
) -> Result<()> {
    let (kind, width) = subframe_header(&mut bs.bits, bps + 1)?;
    let wasted = bps + 1 - width;
    if width <= 32 {
        decode_subframe(bs, kind, width, buf)?;
        for (i, sample) in buf.iter_mut().enumerate() {
            *sample = restore(i, i64::from(*sample) << wasted);
        }
        return Ok(());
    }

    read_wide_side(bs, kind, buf, &mut restore)
}

// Only a 32-bit stereo source without wasted side bits reaches this path.
// Keep the coefficient array off the common path and share this uncommon
// predictor across all three stereo assignments.
#[inline(never)]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The order is at most 32. Summing 32 products of 33 and 15 bits fits in i64."
)]
fn read_wide_side(
    bs: &mut FrameBits<'_>,
    kind: SubFrameType,
    buf: &mut [i32],
    restore: &mut dyn FnMut(usize, i64) -> i32,
) -> Result<()> {
    match kind {
        SubFrameType::Constant => {
            let side = bs.bits.read_bits_leq64_signed(33)?;
            for (i, sample) in buf.iter_mut().enumerate() {
                *sample = restore(i, side);
            }
        }
        SubFrameType::Verbatim => {
            for (i, sample) in buf.iter_mut().enumerate() {
                *sample = restore(i, bs.bits.read_bits_leq64_signed(33)?);
            }
        }
        SubFrameType::FixedLinear(encoded_order) | SubFrameType::Linear(encoded_order) => {
            let order = encoded_order as usize;
            if order > buf.len() {
                return decode_error("flac: predictor order is greater than the block size");
            }
            let mut history = [0i64; 32];
            for value in &mut history[..order] {
                *value = bs.bits.read_bits_leq64_signed(33)?;
            }
            let mut coeffs = [0i32; 32];
            let coeffs = &mut coeffs[..order];
            let shift = match kind {
                SubFrameType::FixedLinear(_) => {
                    // Fixed predictors, oldest sample first. The final value extrapolates
                    // the polynomial at the next sample.
                    let fixed: &[i32] = match order {
                        0 => &[],
                        1 => &[1],
                        2 => &[-1, 2],
                        3 => &[1, -3, 3],
                        4 => &[-1, 4, -6, 4],
                        _ => unreachable!(),
                    };
                    coeffs.copy_from_slice(fixed);
                    0
                }
                _ => read_coefficients(&mut bs.bits, coeffs)?,
            };
            // RFC 9639 limits residuals to signed 32-bit values, including for side channels.
            decode_residual(bs, encoded_order, buf)?;
            for (i, sample) in buf.iter_mut().enumerate() {
                let value = if i < order {
                    history[i]
                } else {
                    let mut sum = 0i64;
                    for (j, coeff) in coeffs.iter().enumerate() {
                        sum += i64::from(*coeff) * history[(i - order + j) % 32];
                    }
                    let value = (sum >> shift) + i64::from(*sample);
                    if !(-(1i64 << 32)..(1i64 << 32)).contains(&value) {
                        return decode_error("flac: invalid 33-bit side sample");
                    }
                    history[i % 32] = value;
                    value
                };
                *sample = restore(i, value);
            }
        }
    }
    Ok(())
}

fn residual_layout(
    bs: &mut BitReader<'_>,
    n_prelude_samples: u32,
    frames: usize,
) -> Result<(usize, u32)> {
    let method_enc = bs.read_bits_leq32(2)?;

    // The FLAC specification defines two residual coding methods: Rice and Rice2. The
    // only difference between the two is the bit width of the Rice parameter. Note the
    // bit width based on the residual encoding method and use the same code path for
    // both cases.
    let param_bit_width = match method_enc {
        0x0 => 4,
        0x1 => 5,
        _ => {
            return decode_error("flac: residual method set to reserved value");
        }
    };

    // Each of the 2^order partitions represents the same number of
    // samples. Right-shifting gives its size, provided the low order
    // bits are zero (i.e., the block length divides evenly).
    let order = bs.read_bits_leq32(4)?;
    let n_partition_samples = frames >> order;
    if n_partition_samples << order != frames {
        return decode_error("flac: block does not divide into equal residual partitions");
    }

    // RFC 9639, Section 9.2.7 requires a residual after the first
    // partition's warm-up. Some FFmpeg streams use exactly the warm-up
    // length. Accept that case as Symphonia does. Its parameter still
    // appears in the bitstream, followed by zero residuals.
    if n_prelude_samples as usize > n_partition_samples {
        return decode_error("flac: residual partition too small for given predictor order");
    }

    Ok((n_partition_samples, param_bit_width))
}

/// Keep the packet slice alongside the bit reader so Rice partitions can be read
/// a word at a time without copying the compressed bytes.
struct FrameBits<'a> {
    data: &'a [u8],
    bits: BitReader<'a>,
}

impl<'a> FrameBits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            bits: BitReader::new(data),
        }
    }

    /// Read signed residuals with Rice parameter k (RFC 9639, Section 9.2.7.2).
    fn read_rice(&mut self, k: u32, mut buf: &mut [i32]) -> Result<()> {
        while !buf.is_empty() {
            // Two complete words are enough to start the loop at any bit alignment.
            if self.bits.bits_left() >= 64 {
                buf = self.read_rice_words(k, buf)?;
            }

            // Read one long code or tail sample with the checked reader. A single
            // outlier must not force the rest of the partition down this path.
            let Some((sample, rest)) = buf.split_first_mut() else {
                break;
            };
            let q = self.bits.read_unary_zeros()?;
            let r = self.bits.read_bits_leq32(k)?;
            // A residual must fit in i32 and may not be i32::MIN (Section
            // 9.2.7.3). Reject overflowing quotients and the all-ones code
            // that maps to that one excluded value.
            let folded = (q << k) | r;
            if q > u32::MAX >> k || folded == u32::MAX {
                return decode_error("flac: residual exceeds signed range");
            }
            *sample = rice_signed_to_i32(folded);
            buf = rest;
        }
        Ok(())
    }

    /// Decode whole codes from the word cache and return the unwritten suffix.
    /// Advancing the output slice lets the loop use one store with a pointer
    /// increment on the AC791N, without keeping a separate count of samples.
    ///
    /// On pi32v2, keeping the checked reader's state out of this loop frees
    /// registers for k and its mask. The extra call costs one stack frame
    /// per run of short codes and saves reloads on each residual.
    #[cfg_attr(target_arch = "pi32v2", inline(never))]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The cache holds at most 63 bits, k <= 30, and offsets stay within the input slice."
    )]
    fn read_rice_words<'b>(&mut self, k: u32, mut buf: &'b mut [i32]) -> Result<&'b mut [i32]> {
        // Start at the byte containing the next unread bit. If the remainder of that
        // byte holds b bits, skip its first (8 - b) mod 8 bits.
        let left = self.bits.bits_left();
        let unread = usize::try_from(left.div_ceil(8)).map_err(|_| Error::UnexpectedEof)?;
        let data = &self.data[self.data.len() - unread..];
        let skip = (left.wrapping_neg() & 7) as u32;

        // The first byte holds at least one unread bit. Peel it and
        // enough bytes to reach a word boundary. The AC791N can then
        // fetch each refill in one aligned load instead of four bytes.
        let (prefix, mut words, tail) = bytemuck::pod_align_to::<u8, u32>(&data[1..]);
        let Ok(extra @ 0..=3) = u32::try_from(prefix.len()) else {
            // The splitter may decline to produce an aligned middle.
            // Leave the reader untouched for the checked path.
            return Ok(buf);
        };

        // Of the first 1..=4 bytes, skip bits already consumed in the
        // first byte and move the remaining 1..=32 bits to the top.
        let mut cache = u64::from(data[0]);
        for &byte in prefix {
            cache = (cache << 8) | u64::from(byte);
        }
        let mut available = 8 * (1 + extra) - skip;
        cache <<= 64 - available;
        let mask = (1u32 << k) - 1;
        while !buf.is_empty() {
            // Append 32 bits below the current prefix. With fewer than 32 bits
            // remaining the shift is in 1..=32, and the cache cannot overflow.
            if available < 32 {
                let Some((&word, rest)) = words.split_first() else {
                    break;
                };
                cache |= u64::from(u32::from_be(word)) << (32 - available);
                available += 32;
                words = rest;
            }

            // A code has q zeros, a stop bit, and k remainder bits. An all-zero
            // word yields q = 32, so the length check covers a missing stop bit.
            let word = (cache >> 32) as u32;
            let q = word.leading_zeros();
            let len = q + 1 + k;
            if len > 32 {
                break;
            }
            // q + k <= 31 ensures q * 2^k + r fits in 31 bits, since
            // q + 1 <= 2^q and the remainder r is less than 2^k.
            let r = (word >> (32 - len)) & mask;
            buf[0] = rice_signed_to_i32((q << k) | r);
            buf = &mut buf[1..];
            cache <<= len;
            available -= len;
        }

        // Return any unconsumed bits to the ordinary reader, including lookahead
        // into the next partition. At most seven leading bits need discarding.
        let end = data.len() - tail.len() - size_of_val(words);
        self.bits = BitReader::new(&data[end - available.div_ceil(8) as usize..]);
        self.bits.ignore_bits(available.wrapping_neg() & 7)?;
        Ok(buf)
    }
}

fn decode_residual(bs: &mut FrameBits<'_>, n_prelude_samples: u32, buf: &mut [i32]) -> Result<()> {
    let (n_partition_samples, param_bit_width) =
        residual_layout(&mut bs.bits, n_prelude_samples, buf.len())?;

    // Decode the first partition as it may have less than n_partition_samples samples.
    decode_rice_partition(
        bs,
        param_bit_width,
        &mut buf[n_prelude_samples as usize..n_partition_samples],
    )?;

    // Decode the remaining partitions.
    for buf_chunk in buf[n_partition_samples..].chunks_mut(n_partition_samples) {
        decode_rice_partition(bs, param_bit_width, buf_chunk)?;
    }

    Ok(())
}

fn decode_rice_partition(
    bs: &mut FrameBits<'_>,
    param_bit_width: u32,
    buf: &mut [i32],
) -> Result<()> {
    // Read the encoding parameter, generally the Rice parameter.
    let rice_param = bs.bits.read_bits_leq32(param_bit_width)?;

    // An all-ones parameter escapes to fixed-width signed residuals.
    // An escaped width of zero encodes an entire partition of zeros.
    if rice_param != (1u32 << param_bit_width).wrapping_sub(1) {
        return bs.read_rice(rice_param, buf);
    }

    match bs.bits.read_bits_leq32(5)? {
        0 => {
            buf.fill(0);
            Ok(())
        }
        width => decode_verbatim(&mut bs.bits, width, buf),
    }
}

#[inline(always)]
fn rice_signed_to_i32(word: u32) -> i32 {
    // RFC 9639, Section 9.2.7.2 folds m to 2m and -m - 1 to 2m + 1.
    // After the shift both yield m. For odd codes, XOR with all ones
    // gives its two's complement bitwise inverse, !m = -m - 1.
    let m = (word >> 1).cast_signed();
    let mask = (word & 1).cast_signed().wrapping_neg();
    m ^ mask
}

#[test]
fn verify_rice_signed_to_i32() {
    assert_eq!(rice_signed_to_i32(0), 0);
    assert_eq!(rice_signed_to_i32(1), -1);
    assert_eq!(rice_signed_to_i32(2), 1);
    assert_eq!(rice_signed_to_i32(3), -2);
    assert_eq!(rice_signed_to_i32(4), 2);
    assert_eq!(rice_signed_to_i32(5), -3);
    assert_eq!(rice_signed_to_i32(6), 3);
    assert_eq!(rice_signed_to_i32(7), -4);
    assert_eq!(rice_signed_to_i32(8), 4);
    assert_eq!(rice_signed_to_i32(9), -5);
    assert_eq!(rice_signed_to_i32(10), 5);

    assert_eq!(rice_signed_to_i32(u32::MAX), -2_147_483_648);
}

/// Undo the order-N fixed predictor by summing its residuals N times (RFC 9639, Section 9.2.5).
fn fixed_predict(order: u32, buf: &mut [i32]) {
    // Write D x[i] = x[i] - x[i - 1]. The fixed predictors encode D^N x[i]. For
    // example, D^2 x[i] = x[i] - 2 x[i - 1] + x[i - 2]. All operations are additions
    // and subtractions, so reducing modulo 2^32 preserves the final i32 exactly.
    fn integrate<const N: usize>(buf: &mut [i32]) {
        let (warmup, residuals) = buf.split_at_mut(N);
        let mut history = [Wrapping(0i32); 4];

        // Each warm-up sample supplies one more difference. After sample i, history[j]
        // holds D^j x[i] for j <= i. Save each value before subtracting its predecessor.
        for (i, &sample) in warmup.iter().enumerate() {
            let mut value = Wrapping(sample);
            for prev in &mut history[..=i] {
                let old = *prev;
                *prev = value;
                value -= old;
            }
        }

        // Invert D from the highest difference down to the sample itself. With N known
        // at compile time, each output needs just N wrapping additions and no products.
        let [mut sample, mut first, mut second, mut third] = history;
        for residual in residuals {
            let mut value = Wrapping(*residual);
            if N >= 4 {
                third += value;
                value = third;
            }
            if N >= 3 {
                second += value;
                value = second;
            }
            if N >= 2 {
                first += value;
                value = first;
            }
            sample += value;
            *residual = sample.0;
        }
    }

    match order {
        0 => (),
        1 => integrate::<1>(buf),
        2 => integrate::<2>(buf),
        3 => integrate::<3>(buf),
        4 => integrate::<4>(buf),
        _ => unreachable!(),
    }
}

/// Reconstruct a linear predictive coding (LPC) subframe in place. The first `order`
/// samples are warm-up samples. Coefficients run from oldest to newest, padded on
/// the left with `N - order` zeros so several orders can share one inner loop.
/// The predictor shifts the dot product right by `coeff_shift` before adding the residual.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Warm-up and history slices are bounded by the order and N. Products fit in i64."
)]
fn lpc_predict<const N: usize>(order: usize, coeffs: &[i32; N], coeff_shift: u32, buf: &mut [i32]) {
    // Order must be less than or equal to the number of coefficients.
    debug_assert!(order <= coeffs.len());

    // The block must contain all the warm-up samples.
    debug_assert!(order <= buf.len());

    // The main, efficient, predictor loop needs N previous samples to run. Since order <= N,
    // calculate enough samples to reach N.
    for i in order..N.min(buf.len()) {
        let predicted = coeffs[N - order..N]
            .iter()
            .zip(&buf[i - order..i])
            .map(|(&c, &sample)| i64::from(c) * i64::from(sample))
            .sum::<i64>();

        buf[i] = buf[i].wrapping_add(low_word(predicted >> coeff_shift));
    }

    // If the pre-fill operation filled the entire sample buffer, return immediately.
    if buf.len() <= N {
        return;
    }

    // A linear predictor forms a signed dot product before the right shift (RFC 9639,
    // Section 9.2.6). The product of a signed 15-bit coefficient and a signed 32-bit
    // sample needs at most 47 bits. Summing up to 32 products adds five bits, so i64
    // suffices. Even 16-bit stereo can require a 17-bit side sample.
    for i in N..buf.len() {
        let history = buf[i - N..i]
            .first_chunk::<N>()
            .expect("N previous samples");
        let predicted = predict(coeffs, history);

        buf[i] = buf[i].wrapping_add(low_word(predicted >> coeff_shift));
    }
}

/// Multiply the chronological samples by the corresponding LPC coefficients.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The sum of up to 32 products of 15-bit coefficients and 32-bit samples fits in i64."
)]
#[inline(always)]
fn predict<const N: usize>(coeffs: &[i32; N], history: &[i32; N]) -> i64 {
    // The FM-1 dot-bench favors unrolled Rust at 4, 6, 8, 10, and 12
    // taps. Keeping coefficients in registers avoids loading them again
    // for every sample. Each constant test below disappears at compile time.
    let mut sum = 0;
    if N <= 12 {
        macro_rules! taps {
            ($($i:literal),*) => {
                $(if $i < N {
                    sum += i64::from(coeffs[$i]) * i64::from(history[$i]);
                })*
            };
        }
        taps!(0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11);
    } else {
        // Orders 13..=32 share one zero-padded 32-tap kernel. Here the
        // AC791N's two-memory-operand instructions beat the portable loop.
        // Both pointers advance in chronological order. The bound above
        // makes the wrapping sum exact, before the single arithmetic shift.
        #[cfg(all(target_arch = "pi32v2", pi32v2_dsp))]
        return pi32v2::dsp::wrapping_dot_i32(coeffs, history);

        #[cfg(not(all(target_arch = "pi32v2", pi32v2_dsp)))]
        for i in 0..N {
            sum += i64::from(coeffs[i]) * i64::from(history[i]);
        }
    }
    sum
}
