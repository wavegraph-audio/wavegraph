// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![doc = include_str!("../README.md")]
#![no_std]
#![forbid(unsafe_code)]

use core::num::NonZeroUsize;
use core::ops::RangeInclusive;
use wavegraph_codec::{AudioSpec, Error, Result, decode_error};

#[cfg(test)]
mod tests;

/// Encoding and byte order of each interleaved sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcmFormat {
    /// Signed 8-bit.
    S8,
    /// Unsigned 8-bit.
    U8,
    /// Signed 16-bit, little-endian.
    S16Le,
    /// Signed 16-bit, big-endian.
    S16Be,
    /// Unsigned 16-bit, little-endian.
    U16Le,
    /// Unsigned 16-bit, big-endian.
    U16Be,
    /// Signed packed 24-bit, little-endian.
    S24Le,
    /// Signed packed 24-bit, big-endian.
    S24Be,
    /// Unsigned packed 24-bit, little-endian.
    U24Le,
    /// Unsigned packed 24-bit, big-endian.
    U24Be,
    /// Signed 32-bit, little-endian.
    S32Le,
    /// Signed 32-bit, big-endian.
    S32Be,
    /// Unsigned 32-bit, little-endian.
    U32Le,
    /// Unsigned 32-bit, big-endian.
    U32Be,
    /// IEEE binary32, little-endian.
    F32Le,
    /// IEEE binary32, big-endian.
    F32Be,
    /// IEEE binary64, little-endian.
    F64Le,
    /// IEEE binary64, big-endian.
    F64Be,
    /// ITU-T G.711 A-law.
    ALaw,
    /// ITU-T G.711 mu-law.
    MuLaw,
}

impl PcmFormat {
    // Integer PCM in WAV and AIFF places valid bits at the most significant
    // end of the container. Precision affects validation, never packet stride.
    #[inline]
    const fn layout(self) -> (usize, RangeInclusive<u32>) {
        use PcmFormat::*;
        match self {
            S8 | U8 => (1, 1..=8),
            S16Le | S16Be | U16Le | U16Be => (2, 1..=16),
            S24Le | S24Be | U24Le | U24Be => (3, 1..=24),
            S32Le | S32Be | U32Le | U32Be => (4, 1..=32),
            F32Le | F32Be => (4, 32..=32),
            F64Le | F64Be => (8, 64..=64),
            ALaw | MuLaw => (1, 16..=16),
        }
    }
}

/// Convert complete interleaved PCM packets to signed 16-bit samples.
/// The decoder retains only the stream format and frame stride.
#[derive(Clone, Copy, Debug)]
pub struct PcmFrameDecoder {
    format: PcmFormat,
    rate: u32,
    frame_bytes: NonZeroUsize,
}

impl PcmFrameDecoder {
    /// Configure the wire format and the optional precision of a sample.
    /// Shorter integer samples must be left-aligned in their containers.
    ///
    /// # Errors
    ///
    /// Returns an error for zero channels, zero rate, invalid precision,
    /// or a frame stride too large for the target.
    pub fn try_new(
        format: PcmFormat,
        spec: AudioSpec,
        bits_per_coded_sample: Option<u32>,
    ) -> Result<Self> {
        if spec.rate == 0 || spec.channels == 0 {
            return decode_error("pcm: expected a nonzero rate and channel count");
        }
        let (bytes, valid_bits) = format.layout();
        // G.711 containers may report the encoded byte or decoded word.
        let encoded = matches!(format, PcmFormat::ALaw | PcmFormat::MuLaw)
            && bits_per_coded_sample == Some(8);
        if !encoded && bits_per_coded_sample.is_some_and(|bits| !valid_bits.contains(&bits)) {
            return decode_error("pcm: inconsistent sample precision");
        }
        let frame_bytes = bytes
            .checked_mul(spec.channels)
            .and_then(NonZeroUsize::new)
            .ok_or(Error::LimitError("pcm: frame size overflow"))?;
        Ok(Self {
            format,
            rate: spec.rate,
            frame_bytes,
        })
    }

    /// Sample rate and channel count of both input and output.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Every encoded sample occupies at least one byte."
    )]
    pub const fn spec(&self) -> AudioSpec {
        // The checked stride is an exact multiple of the encoded
        // width. Recover the channel count only on metadata queries.
        AudioSpec {
            rate: self.rate,
            channels: self.frame_bytes.get() / self.format.layout().0,
        }
    }

    /// Encoded bytes per complete interleaved frame, including all channels.
    #[must_use]
    pub const fn frame_bytes(&self) -> NonZeroUsize {
        self.frame_bytes
    }

    /// Decode into the start of `out`, preserving channel order. Return the
    /// number of frames, each containing `spec().channels` interleaved samples.
    ///
    /// # Errors
    ///
    /// Returns an error without modifying `out` if the packet ends inside a
    /// frame or the output cannot hold all complete frames.
    pub fn decode_into(&mut self, data: &[u8], out: &mut [i16]) -> Result<usize> {
        if !data.len().is_multiple_of(self.frame_bytes.get()) {
            return decode_error("pcm: partial channel frame");
        }
        // Choose the byte order once per packet. Integer conversion preserves
        // the high 16 bits, padding an 8-bit sample on the right. Unsigned
        // values use offset binary. Subtracting 2^15 modulo 2^16 flips just
        // the sign bit, so the same operation also works before truncation.
        use PcmFormat::*;
        match self.format {
            S8 => convert(data, out, |[a]| i16::from_be_bytes([a, 0])),
            U8 => convert(data, out, |[a]| i16::from_be_bytes([a ^ 0x80, 0])),
            S16Le => convert(data, out, i16::from_le_bytes),
            S16Be => convert(data, out, i16::from_be_bytes),
            U16Le => convert(data, out, |s| i16::from_le_bytes(s) ^ i16::MIN),
            U16Be => convert(data, out, |s| i16::from_be_bytes(s) ^ i16::MIN),
            S24Le => convert(data, out, |[_, a, b]| i16::from_le_bytes([a, b])),
            S24Be => convert(data, out, |[a, b, _]| i16::from_be_bytes([a, b])),
            U24Le => convert(data, out, |[_, a, b]| i16::from_le_bytes([a, b ^ 0x80])),
            U24Be => convert(data, out, |[a, b, _]| i16::from_be_bytes([a ^ 0x80, b])),
            S32Le => convert(data, out, |[_, _, a, b]| i16::from_le_bytes([a, b])),
            S32Be => convert(data, out, |[a, b, _, _]| i16::from_be_bytes([a, b])),
            U32Le => convert(data, out, |[_, _, a, b]| i16::from_le_bytes([a, b ^ 0x80])),
            U32Be => convert(data, out, |[a, b, _, _]| i16::from_be_bytes([a ^ 0x80, b])),
            F32Le => convert(data, out, |s| from_f32(f32::from_le_bytes(s))),
            F32Be => convert(data, out, |s| from_f32(f32::from_be_bytes(s))),
            F64Le => convert(data, out, |s| from_f64(f64::from_le_bytes(s))),
            F64Be => convert(data, out, |s| from_f64(f64::from_be_bytes(s))),
            ALaw => convert(data, out, |[s]| alaw_to_linear(s)),
            MuLaw => convert(data, out, |[s]| mulaw_to_linear(s)),
        }?;
        Ok(data.len() / self.frame_bytes)
    }
}

#[inline]
fn convert<const N: usize>(
    data: &[u8],
    out: &mut [i16],
    sample: impl Fn([u8; N]) -> i16,
) -> Result<()> {
    let (words, tail) = data.as_chunks::<N>();
    debug_assert!(tail.is_empty());
    // The packet already contains complete channel frames. Use the
    // sample count from the same split that feeds the conversion loop.
    let out = out
        .get_mut(..words.len())
        .ok_or(Error::LimitError("pcm: output capacity"))?;
    for (dst, &word) in out.iter_mut().zip(words) {
        *dst = sample(word);
    }
    Ok(())
}

// The symmetric scale 2^15 maps -1 exactly to i16::MIN. Rust's saturating
// float-to-integer conversion maps +1 to i16::MAX, truncates fractions
// toward zero, and maps NaN to silence, as in Symphonia's FromSample.
// Keep the input precision throughout so a value just below an integer
// boundary in f64 cannot round up through an intermediate f32.
#[allow(
    clippy::cast_possible_truncation,
    reason = "Truncation toward zero is the PCM conversion."
)]
fn from_f32(value: f32) -> i16 {
    (value * 32_768.0) as i16
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Truncation toward zero is the PCM conversion."
)]
fn from_f64(value: f64) -> i16 {
    (value * 32_768.0) as i16
}

// alaw_to_linear and mulaw_to_linear are adaptations of alaw2linear and ulaw2linear from g711.c by
// SUN Microsystems (unrestricted use license), license text for these parts follow below.
//
// ---
//
// This source code is a product of Sun Microsystems, Inc. and is provided for
// unrestricted use.  Users may copy or modify this source code without
// charge.
//
// SUN SOURCE CODE IS PROVIDED AS IS WITH NO WARRANTIES OF ANY KIND INCLUDING THE
// WARRANTIES OF DESIGN, MERCHANTIBILITY AND FITNESS FOR A PARTICULAR
// PURPOSE, OR ARISING FROM A COURSE OF DEALING, USAGE OR TRADE PRACTICE.
//
// Sun source code is provided with no support and without any obligation on the
// part of Sun Microsystems, Inc. to assist in its use, correction,
// modification or enhancement.
//
// SUN MICROSYSTEMS, INC. SHALL HAVE NO LIABILITY WITH RESPECT TO THE
// INFRINGEMENT OF COPYRIGHTS, TRADE SECRETS OR ANY PATENTS BY THIS SOFTWARE
// OR ANY PART THEREOF.
//
// In no event will Sun Microsystems, Inc. be liable for any lost revenue
// or profits or other special, indirect and consequential damages, even if
// Sun has been advised of the possibility of such damages.
//
// Sun Microsystems, Inc.
// 2550 Garcia Avenue
// Mountain View, California  94043

/// ITU-T G.711, Tables 1a and 1b. Undo alternating-bit inversion, then
/// reconstruct the midpoint of the selected quantization interval.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The maximum magnitude is 504 x 64 = 32,256."
)]
fn alaw_to_linear(byte: u8) -> i16 {
    let code = byte ^ 0x55;
    let segment = (code >> 4) & 7;
    let index = i16::from(code & 15);

    // The first segment has step 16 and midpoint offset 8. Segment one
    // begins at 16 x 16 = 256. Each later segment doubles both the base
    // and the step, so scaling the whole midpoint suffices.
    let midpoint = (index << 4) + 8;
    let magnitude = if segment == 0 {
        midpoint
    } else {
        (256 + midpoint) << (segment - 1)
    };
    if code & 0x80 == 0 {
        -magnitude
    } else {
        magnitude
    }
}

/// ITU-T G.711, Tables 2a and 2b. Complement the code before extracting
/// the sign, segment, and four-bit quantizer index.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The largest biased magnitude is 252 x 128 = 32,256."
)]
fn mulaw_to_linear(byte: u8) -> i16 {
    let code = !byte;
    let segment = (code >> 4) & 7;
    let index = i16::from(code & 15);

    // Each segment doubles the initial step of 8. The biased midpoint
    // starts at 16 x 8 + 8/2 = 132. Remove this bias after scaling to
    // make both signs of the smallest code decode to zero.
    let magnitude = ((132 + (index << 3)) << segment) - 132;
    if code & 0x80 == 0 {
        magnitude
    } else {
        -magnitude
    }
}
