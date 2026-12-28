// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Native FLAC metadata and forward frame scanning (RFC 9639, sections
//! 8 and 9). As in Symphonia and DJFM, a sync pattern in compressed
//! residuals is only a candidate. Check the frame boundary before
//! returning the packet to the decoder.

use crate::{Crc16Ansi, FlacStreamInfo, frame};
use alloc::vec::Vec;
use wavegraph_codec::container::{PacketReader, Source, Tags, Track, Trim, id3, ogg, xiph};
use wavegraph_codec::{AudioSpec, Error, Result, decode_error};

// Section 9.1. Four fixed bytes, up to seven coded number bytes, two
// optional two-byte lengths/rates, and the header CRC.
const MAX_HEADER: usize = 4 + 7 + 2 + 2 + 1;

/// A cursor over the audio frames of one native FLAC stream.
#[derive(Debug)]
pub struct Flac {
    offset: u64,
    end: Option<u64>,
    maximum: usize,
    remaining: Option<u64>,
    buffer: Vec<u8>,
    start: usize,
    eof: bool,
}

/// Read STREAMINFO and optional display tags. The returned extra bytes
/// are the 34-byte payload accepted by [`FlacStreamInfo::parse`].
///
/// # Errors
/// Reports malformed headers, truncated blocks, unsupported channels, or I/O failures.
pub fn open(source: &mut dyn Source, offset: u64, tags: &mut dyn Tags) -> Result<Track<Flac>> {
    // Sections 8.1 and 8.2. The first metadata block has a fixed length
    // regardless of the sample precision or number of channels.
    let mut header = [0; 42];
    source.read_exact_at(offset, &mut header)?;
    if &header[..4] != b"fLaC" || header[4] & 0x7f != 0 || header[5..8] != [0, 0, 34] {
        return decode_error("flac: missing STREAMINFO");
    }
    let info = FlacStreamInfo::parse(&header[8..])?;
    if info.channels > 2 {
        return Err(Error::Unsupported("flac: expected mono or stereo"));
    }

    // The high bit marks the last metadata block. Skip unneeded data
    // (including cover art during scans) by offset without buffering it.
    let mut last = header[4] & 0x80 != 0;
    let mut pos = offset.checked_add(42).ok_or(Error::UnexpectedEof)?;
    while !last {
        let mut block = [0; 4];
        source.read_exact_at(pos, &mut block)?;
        last = block[0] & 0x80 != 0;
        let kind = block[0] & 0x7f;
        if matches!(kind, 0 | 127) {
            return decode_error("flac: invalid metadata block");
        }
        pos = pos.checked_add(4).ok_or(Error::UnexpectedEof)?;
        let len = u32::from_be_bytes([0, block[1], block[2], block[3]]);
        let end = pos
            .checked_add(u64::from(len))
            .ok_or(Error::UnexpectedEof)?;
        if source.byte_len().is_some_and(|length| end > length) {
            return Err(Error::UnexpectedEof);
        }
        if kind == 4 || (kind == 6 && tags.wants_picture()) {
            let mut body = Vec::new();
            let len = usize::try_from(len).map_err(|_| Error::UnexpectedEof)?;
            body.try_reserve_exact(len)
                .map_err(|_| Error::LimitError("flac: metadata too large"))?;
            body.resize(len, 0);
            source.read_exact_at(pos, &mut body)?;
            metadata(kind, &body, tags)?;
        }
        pos = end;
    }

    // STREAMINFO uses a 24-bit compressed size. Zero means unknown.
    // In that case allow any representable size, growing on demand.
    let maximum = match info.frame_byte_len_max {
        0 => 0xff_ffff,
        n => n,
    };
    Ok(Track {
        reader: Flac {
            offset: pos,
            // The footer of the last audio frame precedes any ID3v1 tag.
            // Exclude that tag from both the frame size and the CRC.
            end: id3::id3v1(source, pos, tags)?,
            maximum: usize::try_from(maximum)
                .map_err(|_| Error::LimitError("flac: frame too large"))?,
            remaining: info.n_samples,
            buffer: Vec::new(),
            start: 0,
            eof: false,
        },
        spec: AudioSpec {
            rate: info.sample_rate,
            channels: info.channels,
        },
        frames: info.n_samples,
        extra: header[8..].to_vec(),
    })
}

fn metadata(kind: u8, body: &[u8], tags: &mut dyn Tags) -> Result<()> {
    match kind {
        4 => {
            xiph::comments(body, tags)?;
        }
        6 => {
            // An invalid optional picture does not spoil the audio.
            let _ = xiph::picture(body, tags);
        }
        0 | 127 => return decode_error("flac: invalid metadata block"),
        _ => {}
    }
    Ok(())
}

/// Open an Ogg FLAC logical stream. Each audio packet holds exactly
/// one frame, so no further sync scanning is necessary.
///
/// # Errors
/// Reports invalid, incomplete, or unsupported streams and I/O errors.
pub fn open_ogg(
    source: &mut dyn Source,
    offset: u64,
    tags: &mut dyn Tags,
) -> Result<Track<ogg::Stream>> {
    // Xiph.Org's Ogg FLAC mapping version 1 prefixes native STREAMINFO
    // with a signature, two version bytes, and an optional header count.
    // The last-block bit works even when that count is unknown.
    let (mut reader, (info, extra, mut last)) = ogg::Stream::open(source, offset, |id| {
        if id.len() != 51
            || !id.starts_with(b"\x7fFLAC\x01")
            || &id[9..13] != b"fLaC"
            || id[13] & 0x7f != 0
            || id[14..17] != [0, 0, 34]
        {
            return None;
        }
        let info = FlacStreamInfo::parse(&id[17..]).ok()?;
        (info.channels <= 2).then(|| (info, id[17..].to_vec(), id[13] & 0x80 != 0))
    })?;

    let mut packet = Vec::new();
    while !last {
        if reader.next(source, &mut packet)?.is_none() {
            return Err(Error::UnexpectedEof);
        }
        let (header, body) = packet
            .split_first_chunk::<4>()
            .ok_or(Error::UnexpectedEof)?;
        let len = u32::from_be_bytes([0, header[1], header[2], header[3]]);
        if usize::try_from(len).ok() != Some(body.len()) {
            return decode_error("flac: invalid Ogg metadata length");
        }
        last = header[0] & 0x80 != 0;
        metadata(header[0] & 0x7f, body, tags)?;
    }
    let frames = match info.n_samples {
        Some(total) => Some(total),
        None => reader.last_granule(source)?,
    };
    Ok(Track {
        reader,
        spec: AudioSpec {
            rate: info.sample_rate,
            channels: info.channels,
        },
        frames,
        extra,
    })
}

impl Flac {
    fn refill(&mut self, limit: usize, source: &mut dyn Source) -> Result<()> {
        // Preserve the unfinished frame. Compact only when refilling so
        // a run of short frames can share a single read.
        self.buffer.drain(..self.start);
        self.start = 0;
        let left = self.end.unwrap_or(u64::MAX).saturating_sub(self.offset);
        if left == 0 {
            self.eof = true;
            return Ok(());
        }
        let old = self.buffer.len();
        let n = limit
            .saturating_sub(old)
            .min(8192)
            .min(usize::try_from(left).unwrap_or(usize::MAX));
        if n == 0 {
            return Err(Error::LimitError("flac: frame exceeds STREAMINFO bound"));
        }
        self.buffer
            .try_reserve(n)
            .map_err(|_| Error::LimitError("flac: frame too large"))?;
        self.buffer
            .resize(old.checked_add(n).ok_or(Error::UnexpectedEof)?, 0);
        let read = source.read_at(self.offset, &mut self.buffer[old..])?;
        if read > n {
            return decode_error("flac: invalid read size");
        }
        if read == 0 && self.end.is_some() {
            return Err(Error::UnexpectedEof);
        }
        self.buffer.truncate(old.saturating_add(read));
        self.offset = self
            .offset
            .checked_add(u64::try_from(read).map_err(|_| Error::UnexpectedEof)?)
            .ok_or(Error::UnexpectedEof)?;
        self.eof = read == 0 || self.end == Some(self.offset);
        Ok(())
    }
}

impl PacketReader for Flac {
    fn next(&mut self, source: &mut dyn Source, packet: &mut Vec<u8>) -> Result<Option<Trim>> {
        packet.clear();
        let limit = self
            .maximum
            .checked_add(MAX_HEADER)
            .ok_or(Error::UnexpectedEof)?;
        // Even the smallest frame includes a six-byte header and a
        // two-byte CRC. Leave the final header-sized suffix unclassified
        // until enough bytes arrive to decide a split sync.
        let mut scan = 8;
        let mut checked = 0;
        let mut crc = Crc16Ansi::default();
        let len = 'read: loop {
            let bytes = &self.buffer[self.start..];
            let end = if self.eof {
                bytes.len()
            } else {
                bytes.len().saturating_sub(MAX_HEADER - 1)
            };
            while scan < end {
                // Section 9.3. A good frame including its footer has a
                // zero remainder. Continue the same CRC across false
                // hits so a sync-heavy payload still takes linear time.
                let next = &bytes[scan..];
                if next.starts_with(&[0xff, 0xf8]) || next.starts_with(&[0xff, 0xf9]) {
                    crc.process_buf_bytes(&bytes[checked..scan]);
                    checked = scan;
                    if crc.crc() == 0 && frame::parse(next).is_ok() {
                        break 'read scan;
                    }
                }
                scan = scan.saturating_add(1);
            }
            if self.eof {
                // There is no following sync at the end of the file.
                if bytes.is_empty() {
                    return if self.remaining.unwrap_or_default() == 0 {
                        Ok(None)
                    } else {
                        Err(Error::UnexpectedEof)
                    };
                }
                crc.process_buf_bytes(&bytes[checked..]);
                if crc.crc() != 0 {
                    return decode_error("flac: invalid final frame checksum");
                }
                break bytes.len();
            }
            self.refill(limit, source)?;
        };

        let bytes = &self.buffer[self.start..];
        if len > self.maximum {
            return decode_error("flac: frame exceeds STREAMINFO bound");
        }
        let (header, _) = frame::parse(&bytes[..len])?;
        if let Some(left) = self.remaining {
            self.remaining = Some(
                left.checked_sub(u64::from(header.block_num_samples))
                    .ok_or(Error::DecodeError(
                        "flac: audio exceeds STREAMINFO duration",
                    ))?,
            );
        }
        packet.extend_from_slice(&bytes[..len]);
        self.start = self.start.checked_add(len).ok_or(Error::UnexpectedEof)?;
        Ok(Some(Trim::default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoTags;
    impl Tags for NoTags {
        fn text(&mut self, _: &str, _: &str) {}
    }

    // A forward-only cursor that splits every sync and header field.
    struct Bytes<'a>(&'a [u8], u64);
    impl Source for Bytes<'_> {
        fn byte_len(&self) -> Option<u64> {
            None
        }
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
            assert_eq!(offset, self.1);
            let Some((&b, rest)) = self.0.split_first() else {
                return Ok(0);
            };
            self.0 = rest;
            self.1 = self.1.saturating_add(1);
            buf[0] = b;
            Ok(1)
        }
    }

    fn stream() -> Vec<u8> {
        // DJFM's two constant subframes contain both sync words. The
        // second real frame starts exactly at the declared 14-byte bound.
        let mut data = b"fLaC\x80\0\0\x22".to_vec();
        data.extend([0x10, 0, 0x10, 0, 0, 0, 14, 0, 0, 14]);
        data.extend([0x0a, 0xc4, 0x42, 0xf0, 0, 0, 0x20, 0]);
        data.extend([0; 16]);
        let frame = [
            0xff, 0xf8, 0xc9, 0x18, 0, 0xc2, 0, 0xff, 0xf8, 0, 0xff, 0xf9,
        ];
        let mut crc = Crc16Ansi::default();
        crc.process_buf_bytes(&frame);
        data.extend(frame);
        data.extend(crc.crc().to_be_bytes());
        data.extend([
            0xff, 0xf8, 0xc9, 0x18, 1, 0xc5, 0, 0, 0, 0, 0, 0, 0x2f, 0x9b,
        ]);
        data
    }

    #[test]
    fn split_and_false_syncs() -> Result<()> {
        let data = stream();
        let mut source = Bytes(&data, 0);
        let track = open(&mut source, 0, &mut NoTags)?;
        assert_eq!(track.frames, Some(8192));
        assert_eq!(source.1, 42);
        let mut reader = track.reader;
        let mut packet = Vec::new();
        for frame in data[42..].as_chunks::<14>().0 {
            assert!(reader.next(&mut source, &mut packet)?.is_some());
            assert_eq!(&packet, frame);
        }
        assert!(reader.next(&mut source, &mut packet)?.is_none());
        Ok(())
    }

    #[test]
    fn truncated_final_frame_is_an_error() -> Result<()> {
        let mut data = stream();
        data.pop();
        let mut source = Bytes(&data, 0);
        let mut reader = open(&mut source, 0, &mut NoTags)?.reader;
        let mut packet = Vec::new();
        assert!(reader.next(&mut source, &mut packet)?.is_some());
        assert!(reader.next(&mut source, &mut packet).is_err());
        Ok(())
    }

    #[derive(Default)]
    struct Title(bool);

    impl Tags for Title {
        fn text(&mut self, name: &str, value: &str) {
            self.0 |= matches!(name, "ID3V1_TITLE" | "TITLE") && value == "Test";
        }
    }

    fn check_frames(mut reader: impl PacketReader, mut source: &[u8]) -> Result<()> {
        let mut packet = Vec::new();
        for frame in stream()[42..].as_chunks::<14>().0 {
            assert!(reader.next(&mut source, &mut packet)?.is_some());
            assert_eq!(&packet, frame);
        }
        assert!(reader.next(&mut source, &mut packet)?.is_none());
        Ok(())
    }

    #[test]
    fn legacy_footer_does_not_hide_final_audio() -> Result<()> {
        let mut file = stream();
        let mut tag = [0; 128];
        tag[..7].copy_from_slice(b"TAGTest");
        file.extend(tag);
        let mut title = Title::default();
        let track = open(&mut file.as_slice(), 0, &mut title)?;
        assert!(title.0);
        check_frames(track.reader, &file)
    }

    #[test]
    fn ogg_headers_and_individual_audio_packets() -> Result<()> {
        // Wrap the same frames in Ogg, with an unknown STREAMINFO
        // duration. The last page's granule carries the sample count.
        let native = stream();
        let mut id = b"\x7fFLAC\x01\0\0\x01".to_vec();
        id.extend(&native[..42]);
        id[13] = 0;
        id[31..35].fill(0);
        let comments = b"\x84\0\0\x16\0\0\0\0\x01\0\0\0\x0a\0\0\0TITLE=Test";
        let mut file = Vec::new();
        for (number, flags, granule, laces, body) in [
            (0, 2, 0u64, &[51][..], id.as_slice()),
            (1, 0, 0, &[26], &comments[..]),
            (2, 4, 8192, &[14, 14], &native[42..]),
        ] {
            let mut header = [0; 27];
            header[..4].copy_from_slice(b"OggS");
            header[5] = flags;
            header[6..14].copy_from_slice(&granule.to_le_bytes());
            header[18] = number;
            header[26] = u8::try_from(laces.len()).map_err(|_| Error::UnexpectedEof)?;
            // Bit-at-a-time CRC from RFC 3533 section 6.
            let mut checksum = 0u32;
            for &b in header.iter().chain(laces).chain(body) {
                checksum ^= u32::from(b) << 24;
                for _ in 0..8 {
                    checksum = (checksum << 1) ^ if checksum >> 31 != 0 { 0x04c1_1db7 } else { 0 };
                }
            }
            header[22..26].copy_from_slice(&checksum.to_le_bytes());
            file.extend(header);
            file.extend(laces);
            file.extend(body);
        }
        let mut title = Title::default();
        let track = open_ogg(&mut file.as_slice(), 0, &mut title)?;
        assert!(title.0);
        assert_eq!(track.frames, Some(8192));
        check_frames(track.reader, &file)
    }
}
