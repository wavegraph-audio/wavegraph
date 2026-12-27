// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use wavegraph_codec::{Result, decode_error};

/// FLAC STREAMINFO metadata (RFC 9639, Section 8.2).
///
/// Block lengths and the total sample count are measured in samples per channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlacStreamInfo {
    /// Minimum block length, excluding the possibly shorter final block.
    pub block_len_min: u16,
    /// Maximum block length and required capacity of each PCM plane.
    pub block_len_max: u16,
    /// Minimum compressed frame size in bytes, or zero if unknown.
    pub frame_byte_len_min: u32,
    /// Maximum compressed frame size in bytes, or zero if unknown.
    pub frame_byte_len_max: u32,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Number of channels, from 1 to 8.
    pub channels: usize,
    /// Number of significant bits per PCM sample, from 4 to 32.
    pub bits_per_sample: u32,
    /// Stream length in PCM frames, if declared.
    pub n_samples: Option<u64>,
    /// Optional digest of the entire interleaved stream at source precision.
    /// Frame decoding checks both CRCs and leaves this whole-stream check to the caller.
    pub md5: Option<[u8; 16]>,
}

impl FlacStreamInfo {
    /// Parse the 34-byte STREAMINFO payload, excluding its metadata block header.
    ///
    /// # Errors
    ///
    /// Returns an error if the length or format fields are invalid.
    pub fn parse(data: &[u8]) -> Result<Self> {
        let Ok(bytes) = <&[u8; 34]>::try_from(data) else {
            return decode_error("flac: expected 34 bytes of STREAMINFO");
        };

        // The first two lengths count samples. The next two count compressed
        // bytes and occupy three bytes each, with zero denoting an unknown bound.
        let block_len_min = u16::from_be_bytes([bytes[0], bytes[1]]);
        let block_len_max = u16::from_be_bytes([bytes[2], bytes[3]]);
        let frame_byte_len_min = u32::from_be_bytes([0, bytes[4], bytes[5], bytes[6]]);
        let frame_byte_len_max = u32::from_be_bytes([0, bytes[7], bytes[8], bytes[9]]);

        // The following 64 bits hold the rate (20), channels minus one (3),
        // precision minus one (5), and the sample count (36). A zero count
        // permits streaming without knowing the final length in advance.
        let mut packed = [0; 8];
        packed.copy_from_slice(&bytes[10..18]);
        let packed = u64::from_be_bytes(packed);
        let sample_rate = u32::from_be_bytes([0, bytes[10], bytes[11], bytes[12]]) >> 4;
        let channels = usize::from(((packed >> 41) & 7) as u8) + 1;
        let bits_per_sample = u32::from(((packed >> 36) & 31) as u8) + 1;
        let count = packed & 0x000f_ffff_ffff;
        let mut digest = [0; 16];
        digest.copy_from_slice(&bytes[18..]);

        let info = Self {
            block_len_min,
            block_len_max,
            frame_byte_len_min,
            frame_byte_len_max,
            sample_rate,
            channels,
            bits_per_sample,
            n_samples: (count != 0).then_some(count),
            md5: (digest != [0; 16]).then_some(digest),
        };
        info.validate()?;
        Ok(info)
    }

    // Also check values supplied directly by a caller constructing the struct.
    // Return the channel count and precision in the decoder's compact layout.
    pub(crate) fn validate(&self) -> Result<(u8, u8)> {
        if self.block_len_min < 16
            || self.block_len_min > self.block_len_max
            || self.frame_byte_len_min > 0xff_ffff
            || self.frame_byte_len_max > 0xff_ffff
            || (self.frame_byte_len_max != 0 && self.frame_byte_len_min > self.frame_byte_len_max)
            || !(1..=0x000f_ffff).contains(&self.sample_rate)
            || self
                .n_samples
                .is_some_and(|n| !(1..=0x000f_ffff_ffff).contains(&n))
        {
            return decode_error("flac: invalid STREAMINFO parameters");
        }
        match (
            u8::try_from(self.channels),
            u8::try_from(self.bits_per_sample),
        ) {
            (Ok(channels @ 1..=8), Ok(bits @ 4..=32)) => Ok((channels, bits)),
            _ => decode_error("flac: invalid STREAMINFO parameters"),
        }
    }
}
