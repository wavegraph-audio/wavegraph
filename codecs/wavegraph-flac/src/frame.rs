// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! FLAC frame headers (RFC 9639, Section 9.1). The sync and coded
//! number precede any explicit block length and sample rate.

use crate::crc::header_crc;
use wavegraph_codec::{Error, Result, decode_error};

#[derive(Debug, Clone, Copy)]
pub(crate) enum ChannelAssignment {
    Independent(usize),
    LeftSide,
    RightSide,
    MidSide,
}

pub(crate) struct FrameHeader {
    pub block_num_samples: u16,
    pub channel_assignment: ChannelAssignment,
    pub bits_per_sample: Option<u32>,
    pub sample_rate: Option<u32>,
}

impl FrameHeader {
    pub(crate) fn matches(&self, rate: u32, bps: u32, channels: usize, max_frames: u16) -> bool {
        let count = match self.channel_assignment {
            ChannelAssignment::Independent(count) => count,
            _ => 2,
        };
        self.sample_rate.is_none_or(|value| value == rate)
            && self.bits_per_sample.is_none_or(|value| value == bps)
            && count == channels
            && self.block_num_samples <= max_frames
    }
}

// The header is byte-aligned, even when the first subframe ends mid-byte.
struct Bytes<'a>(&'a [u8]);
impl Bytes<'_> {
    fn byte(&mut self) -> Result<u8> {
        let (&byte, tail) = self.0.split_first().ok_or(Error::UnexpectedEof)?;
        self.0 = tail;
        Ok(byte)
    }

    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes([self.byte()?, self.byte()?]))
    }

    // Section 9.1.5, Table 18 extends UTF-8 to integers of up to 36 bits.
    // A fixed-block stream numbers frames (31 bits, at most six bytes).
    // A variable-block stream numbers samples (36 bits, at most seven).
    fn number(&mut self, variable: bool) -> Result<u64> {
        let first = self.byte()?;
        let bytes = first.leading_ones();
        if bytes == 0 {
            return Ok(u64::from(first));
        }
        if !(2..=7).contains(&bytes) || (!variable && bytes == 7) {
            return decode_error("flac: invalid coded number length");
        }

        // The leading byte has 7 - bytes payload bits. Each continuation
        // contributes six more. Only the shortest encoding is valid.
        let mut n = u64::from(first & (0x7f >> bytes));
        for _ in 1..bytes {
            let b = self.byte()?;
            if b & 0xc0 != 0x80 {
                return decode_error("flac: invalid continuation byte");
            }
            n = (n << 6) | u64::from(b & 0x3f);
        }
        let min_bits = [0, 0, 7, 11, 16, 21, 26, 31][bytes as usize];
        if n < 1u64 << min_bits {
            return decode_error("flac: nonminimal coded number");
        }
        Ok(n)
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Shift counts come from bounded match arms, and the unread suffix is part of data."
)]
pub(crate) fn parse(data: &[u8]) -> Result<(FrameHeader, &[u8])> {
    let mut bytes = Bytes(data);
    let sync = bytes.word()?;
    if sync & !1 != 0xfff8 {
        return decode_error("flac: invalid frame sync");
    }
    let sizes = bytes.byte()?;
    let format = bytes.byte()?;
    if format & 1 != 0 {
        return decode_error("flac: nonzero reserved bit");
    }
    // A single frame can be decoded in isolation. Sequence continuity
    // belongs to the caller that knows the position within the stream.
    bytes.number(sync & 1 != 0)?;

    // Table 14 uses powers of two, multiples of 576, and two explicit
    // encodings of the length minus one. A block cannot have 65,536 samples.
    let block_num_samples = match sizes >> 4 {
        1 => 192,
        code @ 2..=5 => 576u16 << (code - 2),
        6 => u16::from(bytes.byte()?) + 1,
        7 => bytes
            .word()?
            .checked_add(1)
            .ok_or(Error::DecodeError("flac: invalid block length"))?,
        code @ 8..=15 => 256u16 << (code - 8),
        _ => return decode_error("flac: reserved block length"),
    };

    // Tables 15 and 17 allow a zero code to inherit the corresponding
    // STREAMINFO value. Explicit rates use kHz, Hz, or tens of Hz.
    let sample_rate = match sizes & 15 {
        0 => None,
        code @ 1..=11 => Some(
            [
                0, 88200, 176400, 192000, 8000, 16000, 22050, 24000, 32000, 44100, 48000, 96000,
            ][usize::from(code)],
        ),
        12 => Some(u32::from(bytes.byte()?) * 1000),
        13 => Some(u32::from(bytes.word()?)),
        14 => Some(u32::from(bytes.word()?) * 10),
        _ => return decode_error("flac: reserved sample rate"),
    };
    let bits_per_sample = match (format >> 1) & 7 {
        0 => None,
        1 => Some(8),
        2 => Some(12),
        4 => Some(16),
        5 => Some(20),
        6 => Some(24),
        7 => Some(32),
        _ => return decode_error("flac: reserved bit depth"),
    };

    // Table 16 lets the encoder change stereo decorrelation on every frame.
    let channel_assignment = match format >> 4 {
        code @ 0..=7 => ChannelAssignment::Independent(usize::from(code) + 1),
        8 => ChannelAssignment::LeftSide,
        9 => ChannelAssignment::RightSide,
        10 => ChannelAssignment::MidSide,
        _ => return decode_error("flac: reserved channel assignment"),
    };
    let end = data.len() - bytes.0.len();
    if bytes.byte()? != header_crc(&data[..end]) {
        return decode_error("flac: invalid header checksum");
    }
    Ok((
        FrameHeader {
            block_num_samples,
            channel_assignment,
            bits_per_sample,
            sample_rate,
        },
        bytes.0,
    ))
}

#[test]
fn coded_numbers() {
    for (input, expected) in [
        (&[0x24][..], 36),
        (&[0xc2, 0xa2], 162),
        (&[0xe0, 0xa4, 0xb9], 2361),
        (&[0xe2, 0x82, 0xac], 8364),
        (&[0xf0, 0x90, 0x8d, 0x88], 66376),
        (&[0xfd, 0xbf, 0xbf, 0xbf, 0xbf, 0xbf], 0x7fff_ffff),
    ] {
        assert_eq!(Bytes(input).number(false), Ok(expected));
    }
    let highest = [0xfe, 0xbf, 0xbf, 0xbf, 0xbf, 0xbf, 0xbf];
    assert_eq!(Bytes(&highest).number(true), Ok(0x000f_ffff_ffff));
    assert!(Bytes(&highest).number(false).is_err());
    for bad in [
        &[0xff][..],
        &[0x80],
        &[0xc0, 0x80],
        &[0xe1, 0x82],
        &[0xc3, 0x41],
    ] {
        assert!(Bytes(bad).number(true).is_err());
    }
}
