// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Interpret the Layer III fields of the four-byte MPEG audio header.

use crate::Mp3FrameInfo;
use wavegraph_codec::{AudioSpec, Result, decode_error, unsupported_error};

// Layer III rates in kbit/s, indexed by the four-bit bitrate code.
// Code zero denotes free format, and code fifteen is reserved.
const MPEG1_KBPS: [u32; 15] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];
const LSF_KBPS: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MpegVersion {
    Mpeg1,
    Mpeg2,
    Mpeg2p5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelMode {
    Mono,
    Stereo,
    DualMono,
    JointStereo { mid_side: bool, intensity: bool },
}

impl ChannelMode {
    pub fn count(self) -> usize {
        if self == Self::Mono { 1 } else { 2 }
    }
}

pub struct FrameHeader {
    pub version: MpegVersion,
    pub sample_rate_idx: usize,
    pub channel_mode: ChannelMode,
    pub has_crc: bool,
    pub info: Mp3FrameInfo,
}

impl FrameHeader {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Rate indices are at most eight. 144 times 320000 fits u32 and the sample rates are positive."
    )]
    pub fn parse([sync, version_layer, rate_padding, mode]: [u8; 4]) -> Result<Self> {
        // ISO/IEC 11172-3, section 2.4.2.3, packs eleven sync bits, two
        // version bits, two layer bits, and an inverted CRC flag in bytes 0-1.
        if sync != 0xff || version_layer & 0xe0 != 0xe0 {
            return decode_error("mp3: missing frame sync");
        }
        if version_layer & 6 != 2 {
            return decode_error("mp3: expected MPEG Layer III");
        }
        let (version, rate_base) = match (version_layer >> 3) & 3 {
            3 => (MpegVersion::Mpeg1, 0),
            2 => (MpegVersion::Mpeg2, 3),
            0 => (MpegVersion::Mpeg2p5, 6),
            _ => return decode_error("mp3: reserved version"),
        };

        // Within each group, the rate selects the same row in the Layer III
        // scale-factor band tables. Newer profiles halve the previous rates.
        let rate_code = (rate_padding >> 2) & 3;
        if rate_code == 3 {
            return decode_error("mp3: reserved sample rate");
        }
        let sample_rate_idx = rate_base + usize::from(rate_code);
        let rate = [
            44_100, 48_000, 32_000, 22_050, 24_000, 16_000, 11_025, 12_000, 8_000,
        ][sample_rate_idx];

        // A frame carries 576 samples per granule and channel. At R bit/s
        // and F samples/s, 576 / 8 = 72 gives floor(72 * granules * R / F)
        // complete bytes, plus one byte when the padding bit is set.
        let (rates, granules) = if version == MpegVersion::Mpeg1 {
            (&MPEG1_KBPS, 2u32)
        } else {
            (&LSF_KBPS, 1)
        };
        let code = usize::from(rate_padding >> 4);
        let Some(&kbps) = rates.get(code) else {
            return decode_error("mp3: reserved bitrate");
        };
        if kbps == 0 {
            return unsupported_error("mp3: free format requires external framing");
        }
        let bytes = 72 * granules * kbps * 1000 / rate;
        let frame_len = bytes as usize + usize::from(rate_padding & 2 != 0);

        // Mode extensions only describe the joint stereo case. A switch of
        // stereo coding between packets leaves the output layout unchanged.
        let channel_mode = match mode >> 6 {
            0 => ChannelMode::Stereo,
            1 => ChannelMode::JointStereo {
                mid_side: mode & 0x20 != 0,
                intensity: mode & 0x10 != 0,
            },
            2 => ChannelMode::DualMono,
            _ => ChannelMode::Mono,
        };
        let info = Mp3FrameInfo {
            spec: AudioSpec {
                rate,
                channels: channel_mode.count(),
            },
            frame_len,
            frames: 576 * granules as usize,
        };
        Ok(Self {
            version,
            channel_mode,
            info,
            sample_rate_idx,
            has_crc: version_layer & 1 == 0,
        })
    }

    pub fn is_mpeg1(&self) -> bool {
        self.version == MpegVersion::Mpeg1
    }
    pub fn is_mpeg2p5(&self) -> bool {
        self.version == MpegVersion::Mpeg2p5
    }
    pub fn n_channels(&self) -> usize {
        self.info.spec.channels
    }
    pub fn n_granules(&self) -> usize {
        if self.is_mpeg1() { 2 } else { 1 }
    }
    pub fn is_intensity_stereo(&self) -> bool {
        matches!(
            self.channel_mode,
            ChannelMode::JointStereo {
                intensity: true,
                ..
            }
        )
    }
    pub fn side_info_len(&self) -> usize {
        match (self.version, self.channel_mode) {
            (MpegVersion::Mpeg1, ChannelMode::Mono) => 17,
            (MpegVersion::Mpeg1, _) => 32,
            (_, ChannelMode::Mono) => 9,
            _ => 17,
        }
    }
}
