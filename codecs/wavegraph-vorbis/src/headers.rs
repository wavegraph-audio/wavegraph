// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::BitReaderRtl;
use wavegraph_codec::{Result, decode_error, unsupported_error};

#[derive(Debug)]
pub(super) struct IdentHeader {
    pub n_channels: u8,
    pub sample_rate: u32,
    pub bs0_exp: u8,
    pub bs1_exp: u8,
}

/// The packet type for an identification header.
const VORBIS_PACKET_TYPE_IDENTIFICATION: u8 = 1;

/// The minimum block size (64) expressed as a power-of-2 exponent.
const VORBIS_BLOCKSIZE_MIN: u8 = 6;
/// The maximum block size (8192) expressed as a power-of-2 exponent.
const VORBIS_BLOCKSIZE_MAX: u8 = 13;

// Vorbis I section 4.2.2 fixes the identification header at 30 bytes. Skip
// the three bitrate hints at offsets 16..28, which do not affect synthesis.
pub(super) fn read_ident_header(packet: &[u8]) -> Result<IdentHeader> {
    let h = packet
        .first_chunk::<30>()
        .ok_or(wavegraph_codec::Error::UnexpectedEof)?;
    if h[0] != VORBIS_PACKET_TYPE_IDENTIFICATION || &h[1..7] != b"vorbis" || h[29] != 1 {
        return decode_error("vorbis: invalid identification header");
    }
    if h[7..11] != [0; 4] {
        return unsupported_error("vorbis: unsupported version");
    }
    let n_channels = h[11];
    let sample_rate = u32::from_le_bytes([h[12], h[13], h[14], h[15]]);
    let bs0_exp = h[28] & 15;
    let bs1_exp = h[28] >> 4;
    if n_channels == 0
        || sample_rate == 0
        || bs0_exp < VORBIS_BLOCKSIZE_MIN
        || bs0_exp > bs1_exp
        || bs1_exp > VORBIS_BLOCKSIZE_MAX
    {
        return decode_error("vorbis: invalid audio format or block sizes");
    }
    Ok(IdentHeader {
        n_channels,
        sample_rate,
        bs0_exp,
        bs1_exp,
    })
}

pub(super) fn read_time_domain_transforms(bs: &mut BitReaderRtl<'_>) -> Result<()> {
    let count = bs.read_bits_leq32(6)? + 1;

    for _ in 0..count {
        // All these values are placeholders and must be 0.
        if bs.read_bits_leq32(16)? != 0 {
            return decode_error("vorbis: invalid time domain transform");
        }
    }

    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Mode {
    pub block_flag: bool,
    pub mapping: u8,
}

pub(super) fn read_mode(bs: &mut BitReaderRtl<'_>, max_mapping: u8) -> Result<Mode> {
    let block_flag = bs.read_bool()?;
    let window_type = bs.read_bits_leq32(16)? as u16;
    let transform_type = bs.read_bits_leq32(16)? as u16;
    let mapping = bs.read_bits_leq32(8)? as u8;

    // Only window type 0 is allowed in Vorbis 1 (section 4.2.4).
    if window_type != 0 {
        return decode_error("vorbis: invalid window type for mode");
    }

    // Only transform type 0 is allowed in Vorbis 1 (section 4.2.4).
    if transform_type != 0 {
        return decode_error("vorbis: invalid transform type for mode");
    }

    // Mapping number must be exist.
    if mapping >= max_mapping {
        return decode_error("vorbis: invalid mode mapping");
    }

    let mode = Mode {
        block_flag,
        mapping,
    };

    Ok(mode)
}
