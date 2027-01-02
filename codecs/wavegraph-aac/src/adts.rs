// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Strip ADTS headers from a sequence of AAC-LC access units. This follows
//! ISO/IEC 13818-7, `adts_fixed_header` and `adts_variable_header`, and
//! the framing used by Symphonia's AAC reader and WaveGraph DJFM.

use crate::audio_specific_config;
use alloc::vec::Vec;
use wavegraph_codec::container::{PacketReader, Source, Track, Trim, resize_bytes};
use wavegraph_codec::{AudioSpec, Error, Result, decode_error, unsupported_error};

/// Cursor for one AAC raw data block per ADTS frame.
#[derive(Clone, Copy, Debug)]
pub struct Adts {
    spec: AudioSpec,
    offset: u64,
    first: Option<Header>,
}

#[derive(Clone, Copy, Debug)]
struct Header {
    spec: AudioSpec,
    start: u64,
    end: u64,
}

impl Header {
    fn read(source: &mut dyn Source, offset: u64) -> Result<Option<Self>> {
        // EOF is clean only between frames. Keep the first parsed header so
        // probing never has to seek backwards on a sequential source.
        let mut h = [0; 7];
        if source.read_at(offset, &mut h[..1])? == 0 {
            return Ok(None);
        }
        source.read_exact_at(
            offset.checked_add(1).ok_or(Error::UnexpectedEof)?,
            &mut h[1..],
        )?;
        if h[0] != 0xff || h[1] & 0xf6 != 0xf0 {
            return decode_error("adts: invalid sync word or layer");
        }
        if h[2] >> 6 != 1 || h[6] & 3 != 0 {
            return unsupported_error("adts: expected a single AAC-LC block");
        }

        // An ADTS profile is the audio object type minus one. Repack LC
        // (object type 2), the frequency index, and channel configuration
        // as a two-byte AudioSpecificConfig with all three GA flags clear.
        // This reuses the decoder's rate table and reserved-index checks.
        let frequency = (h[2] >> 2) & 15;
        let channels = ((h[2] & 1) << 2) | (h[3] >> 6);
        if frequency == 15 {
            return decode_error("adts: explicit frequency not allowed");
        }
        if !matches!(channels, 1 | 2) {
            return unsupported_error("adts: expected mono or stereo");
        }
        let spec = audio_specific_config(&[
            (2 << 3) | (frequency >> 1),
            (frequency << 7) | (channels << 3),
        ])?;

        // The 13-bit size includes the fixed seven bytes and optional
        // two-byte CRC. Consume the CRC without verifying it.
        let length = (u64::from(h[3] & 3) << 11) | (u64::from(h[4]) << 3) | u64::from(h[5] >> 5);
        let crc = h[1] & 1 == 0;
        let start = offset
            .checked_add(if crc { 9 } else { 7 })
            .ok_or(Error::UnexpectedEof)?;
        let end = offset.checked_add(length).ok_or(Error::UnexpectedEof)?;
        if end <= start || source.byte_len().is_some_and(|len| end > len) {
            return decode_error("adts: invalid frame length");
        }
        if crc {
            source.read_exact_at(start.saturating_sub(2), &mut [0; 2])?;
        }
        Ok(Some(Self { spec, start, end }))
    }
}

/// Read the first header at the offset following any leading tags.
/// ADTS carries no total frame count.
///
/// # Errors
/// Rejects empty, truncated, or unsupported streams.
pub fn open(source: &mut dyn Source, offset: u64) -> Result<Track<Adts>> {
    let first = Header::read(source, offset)?.ok_or(Error::UnexpectedEof)?;
    Ok(Track {
        spec: first.spec,
        frames: None,
        extra: Vec::new(),
        reader: Adts {
            spec: first.spec,
            offset,
            first: Some(first),
        },
    })
}

impl PacketReader for Adts {
    fn next(&mut self, source: &mut dyn Source, packet: &mut Vec<u8>) -> Result<Option<Trim>> {
        let header = match self.first.take() {
            Some(first) => first,
            None => match Header::read(source, self.offset)? {
                Some(header) => header,
                None => return Ok(None),
            },
        };
        if header.spec != self.spec {
            return unsupported_error("adts: rate or channel count changed");
        }

        let len = usize::try_from(header.end.saturating_sub(header.start))
            .map_err(|_| Error::LimitError("adts: packet too large"))?;
        resize_bytes(packet, len)?;
        source.read_exact_at(header.start, packet)?;
        self.offset = header.end;
        Ok(Some(Trim::default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_crc_and_stops_at_exact_frame_boundaries() -> Result<()> {
        let mut bytes: &[u8] = &[
            0xff, 0xf0, 0x50, 0x80, 1, 0x7f, 0xfc, 0xaa, 0xbb, 1, 2, 0xff, 0xf1, 0x50, 0x80, 1,
            0x1f, 0xfc, 3,
        ];
        let track = open(&mut bytes, 0)?;
        assert_eq!(
            track.spec,
            AudioSpec {
                channels: 2,
                rate: 44_100
            }
        );
        assert_eq!(track.frames, None);

        let mut reader = track.reader;
        let mut packet = Vec::new();
        for expected in [&[1, 2][..], &[3]] {
            assert_eq!(reader.next(&mut bytes, &mut packet)?, Some(Trim::default()));
            assert_eq!(packet, expected);
        }
        assert_eq!(reader.next(&mut bytes, &mut packet)?, None);
        Ok(())
    }

    #[test]
    fn checks_profile_frequency_channels_length_and_continuity() -> Result<()> {
        let valid = [0xff, 0xf1, 0x50, 0x80, 1, 0x1f, 0xfc, 1];
        for (index, byte) in [
            (1, 0xf0),
            (2, 0x10),
            (2, 0x74),
            (2, 0x7c),
            (3, 0xc0),
            (5, 0x3f),
            (6, 0xfd),
        ] {
            let mut h = valid;
            h[index] = byte;
            assert!(open(&mut h.as_slice(), 0).is_err());
        }

        let mut input = valid.repeat(2);
        input[10] = 0x4c;
        let mut source = input.as_slice();
        let mut reader = open(&mut source, 0)?.reader;
        let mut packet = Vec::new();
        reader.next(&mut source, &mut packet)?;
        assert!(reader.next(&mut source, &mut packet).is_err());
        Ok(())
    }
}
