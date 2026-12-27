// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "ALAC fields use fixed bit widths. The cookie caps frames at 65536 and the predictor order fits five bits. Unbounded sample arithmetic wraps explicitly."
)]

use core::cmp::min;
use wavegraph_codec::{AudioSpec, BitReader, Error, Result, decode_error, unsupported_error};

/// Single Channel Element (SCE) tag.
const ALAC_ELEM_TAG_SCE: u32 = 0;
/// Channel Pair Element (CPE) tag.
const ALAC_ELEM_TAG_CPE: u32 = 1;
/// Coupling Channel Element CCE tag.
const ALAC_ELEM_TAG_CCE: u32 = 2;
/// LFE Channel Element (LFE) tag.
const ALAC_ELEM_TAG_LFE: u32 = 3;
/// Data Stream Element (DSE) tag.
const ALAC_ELEM_TAG_DSE: u32 = 4;
/// Program Control Element (PCE) tag.
const ALAC_ELEM_TAG_PCE: u32 = 5;
/// Fill Element (FIL) tag.
const ALAC_ELEM_TAG_FIL: u32 = 6;
/// Frame End Element (END) tag.
const ALAC_ELEM_TAG_END: u32 = 7;

// The ALAC channel sequence differs from speaker order. For example, Apple
// encodes the center before left and right in the three-channel layout.
// Index by channel count minus one, then by the element's channel number.
const CHANNEL_MAP: [[u8; 8]; 8] = [
    [0, 0, 0, 0, 0, 0, 0, 0],
    [0, 1, 0, 0, 0, 0, 0, 0],
    [2, 0, 1, 0, 0, 0, 0, 0],
    [2, 0, 1, 3, 0, 0, 0, 0],
    [2, 0, 1, 3, 4, 0, 0, 0],
    [2, 0, 1, 4, 5, 3, 0, 0],
    [2, 0, 1, 5, 6, 4, 3, 0],
    [2, 4, 5, 0, 1, 6, 7, 3],
];

// Apple Lossless Magic Cookie Description, ALACSpecificConfig. Only keep
// values used by the entropy decoder, sample reconstruction, and caller.
#[derive(Clone, Copy, Debug)]
struct MagicCookie {
    frame_length: u32,
    bit_depth: u8,
    pb: u8,
    mb: u8,
    kb: u8,
    spec: AudioSpec,
}

impl MagicCookie {
    fn read(mut data: &[u8]) -> Result<Self> {
        // Legacy cookies may include the original format and ALAC atom headers.
        for tag in [b"frma", b"alac"] {
            if data.get(4..8) == Some(tag) {
                data = data.get(12..).ok_or(Error::UnexpectedEof)?;
            }
        }
        if !matches!(data.len(), 24 | 48) {
            return decode_error("alac: invalid cookie length");
        }
        if data[4] != 0 {
            return unsupported_error("alac: unsupported cookie version");
        }
        let frame_length = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        let bit_depth = data[5];
        let channels = usize::from(data[9]);
        let rate = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);

        if frame_length > 16 * 4096 {
            return unsupported_error("alac: frame length too large");
        }
        if frame_length == 0
            || !(1..=32).contains(&bit_depth)
            || rate == 0
            || !(1..=8).contains(&channels)
        {
            return decode_error("alac: invalid configuration");
        }

        // The optional ALACChannelLayoutInfo must name the same layout as
        // the implicit mapping. Core Audio uses the low 16 bits for the count.
        const LAYOUTS: [u32; 8] = [
            0x64_0001, 0x65_0002, 0x71_0003, 0x74_0004, 0x78_0005, 0x7c_0006, 0x8e_0007, 0x7f_0008,
        ];
        if data.len() == 48
            && (&data[24..36] != b"\0\0\0\x18chan\0\0\0\0"
                || data[36..40] != LAYOUTS[channels - 1].to_be_bytes()
                || data[40..] != [0; 8])
        {
            return decode_error("alac: invalid channel layout");
        }
        Ok(Self {
            frame_length,
            bit_depth,
            pb: data[6],
            mb: data[7],
            kb: data[8],
            spec: AudioSpec { rate, channels },
        })
    }
}

// A five-bit predictor order allows up to 31 adaptive coefficients.
// Adaptation can move them beyond their initial signed 16-bit range.
const MAX_ORDER: usize = 31;

#[derive(Debug)]
struct ElementChannel<'a> {
    bps: u32,
    kb: u32,
    mb: u32,
    mode: u32,
    shift: u32,
    pb_factor: u32,
    lpc_order: usize,
    coefficients: BitReader<'a>,
}

impl<'a> ElementChannel<'a> {
    fn try_read(bs: &mut BitReader<'a>, config: &MagicCookie, bps: u8) -> Result<Self> {
        let mode = bs.read_bits_leq32(4)?;
        let shift = bs.read_bits_leq32(4)?;
        let pb_factor = (bs.read_bits_leq32(3)? * u32::from(config.pb)) >> 2;
        let lpc_order = bs.read_bits_leq32(5)?;

        // Both channel headers precede either residual stream. Validate
        // the whole field now, but leave the coefficients in the packet
        // until this channel owns the shared predictor workspace.
        let coefficients = bs.clone();
        bs.ignore_bits(16 * lpc_order)?;

        Ok(ElementChannel {
            bps: u32::from(bps),
            kb: u32::from(config.kb),
            mb: u32::from(config.mb),
            mode,
            shift,
            pb_factor,
            lpc_order: usize::try_from(lpc_order)
                .map_err(|_| Error::DecodeError("alac: invalid predictor order"))?,
            coefficients,
        })
    }

    fn read_residuals(&mut self, bs: &mut BitReader<'_>, out: &mut [i32]) -> Result<()> {
        let out_len = out.len();

        let mut mb = self.mb;
        let mut sign_toggle = 0;
        let mut zero_run_end = 0;

        for (i, sample) in out.iter_mut().enumerate() {
            // If the current sample is within a run of zeros, write silence into the caller's plane.
            if i < zero_run_end {
                *sample = 0;
                continue;
            }

            let k = lg3a(mb);
            let val = read_rice_code(bs, k.min(self.kb), self.bps)?.wrapping_add(sign_toggle);

            *sample = rice_code_to_signed(val);

            if val > 0xffff {
                mb = 0xffff;
            } else {
                // If `val` and `pb_factor` are forced to be very large by the bitstream, their
                // product can't overflow a u32, but it can overflow `mb` when added over multiple
                // iterations.
                mb = mb
                    .wrapping_add(self.pb_factor * val)
                    .wrapping_sub(self.pb_factor.wrapping_mul(mb) >> 9);
            }

            sign_toggle = 0;

            // In this special case, a run of zeros is signalled.
            if mb < 128 && i + 1 < out_len {
                // This subtraction cannot overflow because mb is a u32 and < 128. Therefore, mb
                // will always have 25 leading zeros.
                let k = mb.leading_zeros() - 24 + ((mb + 16) >> 6);

                // The decoded rice code indicates the length of the run of zeros.
                let zeros = read_rice_code(bs, k.min(self.kb), 16)?;

                if zeros < 0xffff {
                    sign_toggle = 1;
                }

                mb = 0;
                zero_run_end = i + 1 + zeros as usize;
            }
        }
        Ok(())
    }

    fn predict(&mut self, out: &mut [i32], work: &mut [i32; MAX_ORDER]) -> Result<()> {
        // Modes other than 0 and 15 are invalid.
        if self.mode > 0 && self.mode < 15 {
            return decode_error("alac: invalid mode");
        }

        // An order of 0 indicates no prediction is done (the residuals are the samples).
        // If the output buffer is empty, there is nothing to predict.
        if self.lpc_order == 0 || out.is_empty() {
            return Ok(());
        }

        // Decoding is performed on signed 32-bit numbers, however, the actual predicted samples
        // have a bit-width of `pred_bits`. Therefore, the top `32 - pred_bits` bits should be
        // clipped.
        let num_clip_bits = 32 - self.bps;

        // An order of 31, or a mode of 15, are special cases where the predictor runs twice. The
        // first-pass uses a first-order prediction. The second pass is then the regular prediction
        // using the coefficients from the bitstream.
        if self.lpc_order == 31 || self.mode == 15 {
            for i in 1..out.len() {
                out[i] = clip_msbs(out[i].wrapping_add(out[i - 1]), num_clip_bits);
            }
        }

        // ALAC sends the newest coefficient first. Store the taps
        // oldest first so prediction and adaptation can both walk
        // forward through the history and the corresponding weights.
        let order = self.lpc_order;
        let coeffs = &mut work[..order];
        for coeff in coeffs.iter_mut().rev() {
            *coeff = self.coefficients.read_bits_leq32_signed(16)?;
        }

        // Process warm-up samples.
        // The loop is bounded by `out.len()` to prevent out-of-bounds access if the frame is
        // shorter than the LPC order.
        for i in 1..min(1 + order, out.len()) {
            out[i] = clip_msbs(out[i].wrapping_add(out[i - 1]), num_clip_bits);
        }

        // Each tap predicts a difference from the oldest sample. The
        // predictor adds that sample back after rounding the weighted sum.
        for i in 1 + order..out.len() {
            // A full-scale difference can require 33 signed bits. Widen the
            // adaptation residual before multiplying it by the tap index.
            let mut res = i64::from(out[i]);

            // The anchor immediately precedes the order most recent samples.
            let past0 = out[i - order - 1];

            // Both slices span exactly the predictor order.
            let history = &out[i - order..i];
            let sum = coeffs
                .iter()
                .zip(history)
                .map(|(&coeff, &s)| coeff.wrapping_mul(s.wrapping_sub(past0)))
                .fold(0i32, |sum, s| sum.wrapping_add(s));

            // Rewrite `1 << (self.shift - 1)` as `(1 << self.shift) >> 1` to prevent overflowing
            // when shift is 0.
            let val = (sum.wrapping_add((1 << self.shift) >> 1)) >> self.shift;
            let sample = clip_msbs(out[i].wrapping_add(past0).wrapping_add(val), num_clip_bits);

            // Adjust the coefficients if the initial value of the residual was not 0.
            if res != 0 {
                let iter = coeffs.iter_mut().zip(history).enumerate();

                // Note the subtle change in operations and signs for the following two cases.
                if res > 0 {
                    // Positive residual case.
                    for (j, (coeff, &sample)) in iter {
                        let val = i64::from(past0) - i64::from(sample);
                        let sign = val.signum();

                        *coeff -= sign as i32;

                        res -= (1 + j as i64) * ((sign * val) >> self.shift);

                        if res <= 0 {
                            break;
                        }
                    }
                } else {
                    // Negative residual case.
                    for (j, (coeff, &sample)) in iter {
                        let val = i64::from(past0) - i64::from(sample);
                        let sign = val.signum();

                        *coeff += sign as i32;

                        res -= (1 + j as i64) * ((-sign * val) >> self.shift);

                        if res >= 0 {
                            break;
                        }
                    }
                }
            }
            out[i] = sample;
        }

        Ok(())
    }
}

/// Decodes independently framed Apple Lossless packets from an MP4 or Core Audio Format container.
///
/// Output samples are signed, left-aligned `i32` values in speaker order, starting
/// with left and right for stereo. The decoder borrows the compressed bytes. Uncompressed
/// low-order bits for high-resolution audio are read directly from the packet, so all
/// per-sample storage is supplied by the output planes.
#[derive(Clone, Copy, Debug)]
pub struct AlacFrameDecoder {
    config: MagicCookie,
}

impl AlacFrameDecoder {
    /// Configure the decoder from the track's ALAC magic cookie.
    ///
    /// # Errors
    ///
    /// Rejects malformed or unsupported configurations and channel layouts.
    pub fn try_new(extra_data: &[u8]) -> Result<Self> {
        Ok(Self {
            config: MagicCookie::read(extra_data)?,
        })
    }

    /// Return the sample rate and channel count declared by the cookie.
    #[must_use]
    pub fn spec(&self) -> AudioSpec {
        self.config.spec
    }

    /// Return the largest possible number of samples per channel in a packet.
    #[must_use]
    pub fn max_frames(&self) -> usize {
        self.config.frame_length as usize
    }

    /// Each packet supplies all predictors and samples, so seeking needs no cleanup.
    pub fn reset(&mut self) {}

    /// Decode one packet into left-aligned signed PCM and return the frame count.
    /// A short final packet only needs room for its actual number of samples.
    ///
    /// # Errors
    ///
    /// An undersized output fails before any samples are written and can be
    /// retried. Discard the output if decoding a malformed packet fails.
    pub fn decode_into(&mut self, frame: &[u8], output: &mut [&mut [i32]]) -> Result<usize> {
        let mut bs = BitReader::new(frame);
        let mut tag = next_channel_element(&mut bs)?;
        let mut element = Element::read(&self.config, &mut bs)?;
        let frames = element.num_samples;
        let num_channels = self.spec().channels;
        let channel_map = &CHANNEL_MAP[num_channels - 1];

        // Check all planes before writing the first sample. Each element
        // then borrows only its own one or two planes in speaker order.
        let planes = output
            .get_mut(..num_channels)
            .filter(|planes| planes.iter().all(|plane| plane.len() >= frames))
            .ok_or(Error::LimitError("alac: insufficient output space"))?;

        let mut channel = 0;
        loop {
            let first = usize::from(channel_map[channel]);
            channel += 1;
            let (out0, out1) = if tag == ALAC_ELEM_TAG_CPE {
                if channel == num_channels {
                    return decode_error("alac: too many channels in packet");
                }
                let second = usize::from(channel_map[channel]);
                channel += 1;
                let [left, right] = planes
                    .get_disjoint_mut([first, second])
                    .map_err(|_| Error::DecodeError("alac: invalid channel mapping"))?;
                (&mut left[..frames], Some(&mut right[..frames]))
            } else {
                (&mut planes[first][..frames], None)
            };

            decode_sce_or_cpe(&self.config, &mut bs, &element, out0, out1)?;
            if channel == num_channels {
                break;
            }
            tag = next_channel_element(&mut bs)?;
            element = Element::read(&self.config, &mut bs)?;
            if element.num_samples != frames {
                return decode_error("alac: channel elements have different lengths");
            }
        }

        Ok(frames)
    }
}

fn next_channel_element(bs: &mut BitReader<'_>) -> Result<u32> {
    loop {
        let tag = bs.read_bits_leq32(3)?;
        match tag {
            ALAC_ELEM_TAG_SCE | ALAC_ELEM_TAG_CPE | ALAC_ELEM_TAG_LFE => return Ok(tag),
            ALAC_ELEM_TAG_DSE => {
                let _tag = bs.read_bits_leq32(4)?;
                let align = bs.read_bool()?;
                let mut count = bs.read_bits_leq32(8)?;
                if count == 255 {
                    count += bs.read_bits_leq32(8)?;
                }
                if align {
                    bs.realign();
                }
                bs.ignore_bits(8 * count)?;
            }
            ALAC_ELEM_TAG_FIL => {
                let mut count = bs.read_bits_leq32(4)?;
                if count == 15 {
                    count = count - 1 + bs.read_bits_leq32(8)?;
                }
                bs.ignore_bits(8 * count)?;
            }
            ALAC_ELEM_TAG_END => return decode_error("alac: missing channel element"),
            ALAC_ELEM_TAG_CCE | ALAC_ELEM_TAG_PCE => {
                return decode_error("alac: unsupported element");
            }
            _ => unreachable!(),
        }
    }
}

struct Element {
    num_samples: usize,
    shift: u8,
    is_uncompressed: bool,
}

impl Element {
    fn read(config: &MagicCookie, bs: &mut BitReader<'_>) -> Result<Self> {
        let _instance_tag = bs.read_bits_leq32(4)?;
        if bs.read_bits_leq32(12)? != 0 {
            return decode_error("alac: unused header bits not 0");
        }
        let partial = bs.read_bool()?;
        let shift = 8 * bs.read_bits_leq32(2)? as u8;
        let is_uncompressed = bs.read_bool()?;
        if shift >= 24 || shift >= config.bit_depth {
            return decode_error("alac: invalid shift value");
        }
        let frames = if partial {
            bs.read_bits_leq32(32)?
        } else {
            config.frame_length
        };
        if frames == 0 || frames > config.frame_length {
            return decode_error("alac: invalid frame length");
        }
        Ok(Self {
            num_samples: frames as usize,
            shift,
            is_uncompressed,
        })
    }
}

/// Decode one single-channel or channel-pair element. The destination planes are exactly
/// as long as this element.
fn decode_sce_or_cpe(
    config: &MagicCookie,
    bs: &mut BitReader<'_>,
    element: &Element,
    out0: &mut [i32],
    mut out1: Option<&mut [i32]>,
) -> Result<()> {
    let is_cpe = out1.is_some();
    let Element {
        num_samples,
        shift,
        is_uncompressed,
    } = *element;
    if !is_uncompressed {
        // The bits per sample for samples that are not rice coded. This may be less-than the
        // bit-depth if the lower sample bits will be encoded separately. If decoding a CPE, each
        // channel gets an extra bit allocated to it for mid-side encoding.
        let bps = config.bit_depth - shift + u8::from(is_cpe);

        if bps > 32 {
            return decode_error("alac: bits per coded sample exceed 32");
        }

        let mid_side_shift = bs.read_bits_leq32(8)? as u8;
        let mid_side_weight = bs.read_bits_leq32_signed(8)?;

        // For SCE elements, the mid-side parameters must (should?) be 0.
        if !is_cpe && (mid_side_shift != 0 || mid_side_weight != 0) {
            return decode_error("alac: invalid mixing information for mono channel");
        }

        // Read the headers for each channel in the element.
        let mut elem0 = ElementChannel::try_read(bs, config, bps)?;
        let mut elem1 = if is_cpe {
            Some(ElementChannel::try_read(bs, config, bps)?)
        } else {
            None
        };

        // The low-order bits precede the residuals. A second cursor can read them back
        // directly from the packet after prediction without a per-sample scratch buffer.
        let mut tails = bs.clone();
        if shift > 0 {
            let channels = if is_cpe { 2 } else { 1 };
            bs.ignore_bits(u32::from(shift) * num_samples as u32 * channels)?;
        }

        // Prediction completes in the output plane. The next channel
        // can overwrite every tap, including any adapted by the first.
        let mut work = [0; MAX_ORDER];
        elem0.read_residuals(bs, out0)?;
        elem0.predict(out0, &mut work)?;

        if let Some(out1) = out1.as_mut() {
            let elem1 = match elem1.as_mut() {
                Some(e) => e,
                None => return decode_error("alac: missing second channel element"),
            };

            elem1.read_residuals(bs, out1)?;
            elem1.predict(out1, &mut work)?;

            if mid_side_weight != 0 {
                // The ALAC mixing shift applies to a 32-bit sample.
                if mid_side_shift > 31 {
                    return decode_error("alac: mid_side_shift is greater than 31 bit");
                }

                decorrelate_mid_side(out0, out1, mid_side_weight, mid_side_shift);
            }
        }

        if shift > 0 {
            if let Some(out1) = out1.as_deref_mut() {
                for (s0, s1) in out0.iter_mut().zip(out1) {
                    *s0 = (*s0 << shift) | tails.read_bits_leq32(u32::from(shift))? as i32;
                    *s1 = (*s1 << shift) | tails.read_bits_leq32(u32::from(shift))? as i32;
                }
            } else {
                for s0 in &mut *out0 {
                    *s0 = (*s0 << shift) | tails.read_bits_leq32(u32::from(shift))? as i32;
                }
            }
        }
    } else {
        // Read uncompressed samples directly from the bitstream.
        if let Some(out1) = out1.as_mut() {
            // For a CPE, the samples are interleaved.
            for (s0, s1) in out0.iter_mut().zip(&mut **out1) {
                *s0 = bs.read_bits_leq32_signed(u32::from(config.bit_depth))?;
                *s1 = bs.read_bits_leq32_signed(u32::from(config.bit_depth))?;
            }
        } else {
            for s0 in out0.iter_mut() {
                *s0 = bs.read_bits_leq32_signed(u32::from(config.bit_depth))?;
            }
        }
    }

    let align = 32 - config.bit_depth;
    if align > 0 {
        for sample in out0.iter_mut().chain(out1.into_iter().flatten()) {
            *sample <<= align;
        }
    }
    Ok(())
}

#[inline(always)]
fn lg3a(val: u32) -> u32 {
    31 - ((val >> 9) + 3).leading_zeros()
}

/// Read a rice code from the bitstream.
#[inline(always)]
fn read_rice_code(bs: &mut BitReader<'_>, k: u32, bps: u32) -> Result<u32> {
    let prefix = bs.read_unary_ones_capped(9)?;

    // If the prefix is > 8, the value is read as an arbitrary width unsigned integer.
    let value = if prefix > 8 {
        bs.read_bits_leq32(bps)?
    } else if k > 1 {
        // The reference decoder specifies prefix to be multiplied by a parameter `m`. The parameter
        // `m` is always `(1<<k)-1` which is `2^k - 1`. This can be rewritten using a bit-shift.
        let value = (prefix << k) - prefix;

        // Ideally, we need to read, but not consume, `k` bits here. This is because if the value is
        // less-than 2 we must only consume `k-1` bits. The bit reader does not support peeking,
        // therefore, we read the `k-1` top-most bits. If the value is > 0, then the `k`-bit value
        // would be > 2. In that case, we'll then read the least-significant bit in a second read
        // operation.
        let suffix = bs.read_bits_leq32(k - 1)?;

        if suffix > 0 {
            // Shift suffix left by 1 because it is missing its LSb, and then read the missing bit.
            value + (suffix << 1) + bs.read_bit()? - 1
        } else {
            value
        }
    } else if k == 1 {
        prefix
    } else {
        0
    };

    Ok(value)
}

/// Converts the unsigned rice code into a signed i32.
#[inline(always)]
fn rice_code_to_signed(val: u32) -> i32 {
    // The last bit of the decoded rice value is the sign-bit. See FLAC decoder for a derivation
    // of this function.
    (val >> 1) as i32 ^ -((val & 0x1) as i32)
}

/// Clips `num` most significant bits from the provided value and returns the result.
#[inline(always)]
fn clip_msbs(val: i32, num: u32) -> i32 {
    (val << num) >> num
}

/// Restore left and right from ALAC's weighted mid and side samples.
/// The side sample is left minus right. The mid sample is right plus
/// the scaled side. Widen the product before shifting so the scale
/// does not lose the high bits of a full-scale difference.
fn decorrelate_mid_side(out0: &mut [i32], out1: &mut [i32], weight: i32, shift: u8) {
    debug_assert_eq!(out0.len(), out1.len());

    for (s0, s1) in out0.iter_mut().zip(out1.iter_mut()) {
        let delta = (i64::from(*s1) * i64::from(weight)) >> shift;
        *s0 = s0.wrapping_add(*s1).wrapping_sub(delta as i32);
        *s1 = s0.wrapping_sub(*s1);
    }
}
