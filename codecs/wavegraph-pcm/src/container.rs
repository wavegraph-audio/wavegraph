// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Read PCM from RIFF WAVE, AIFF, and AIFF-C with bounded packet storage.
//!
//! The two families use the same chunk layout with different byte orders.
//! Walk the chunk headers once, skipping the sample payload to collect tags
//! even after the audio. Keep the checked sample range and its decoder together.
//! Format mappings follow Symphonia 0.6.1's RIFF readers and the Microsoft
//! WAVEFORMATEXTENSIBLE and Apple AIFF-C specifications.

use crate::{AudioSpec, Error, PcmFormat, PcmFrameDecoder, Result, decode_error};
use alloc::vec::Vec;
use wavegraph_codec::container::{
    PacketReader, Source, Tags, Track, Trim, id3, resize_bytes, utf8_lossy,
};

/// PCM packets and the exact layout used to compute their byte boundaries.
#[derive(Clone, Copy, Debug)]
pub struct Pcm {
    decoder: PcmFrameDecoder,
    offset: u64,
    remaining: u64,
}

impl Pcm {
    /// A decoder ready to consume these packets.
    #[must_use]
    pub const fn decoder(&self) -> PcmFrameDecoder {
        self.decoder
    }
}

impl PacketReader for Pcm {
    fn next(&mut self, source: &mut dyn Source, packet: &mut Vec<u8>) -> Result<Option<Trim>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        let frames = self.remaining.min(2048);
        let len = usize::try_from(frames)
            .ok()
            .and_then(|n| n.checked_mul(self.decoder.frame_bytes().get()))
            .ok_or(Error::LimitError("pcm: packet size"))?;
        resize_bytes(packet, len)?;
        source.read_exact_at(self.offset, packet)?;
        self.offset = advance(
            self.offset,
            u64::try_from(len).map_err(|_| Error::UnexpectedEof)?,
        )?;
        self.remaining = self.remaining.saturating_sub(frames);
        Ok(Some(Trim::default()))
    }
}

type Size = fn([u8; 4]) -> u32;

fn advance(offset: u64, bytes: u64) -> Result<u64> {
    offset
        .checked_add(bytes)
        .ok_or(Error::LimitError("pcm: file offset"))
}

#[derive(Clone, Copy)]
struct Chunk {
    id: [u8; 4],
    start: u64,
    len: u32,
}

impl Chunk {
    fn end(self) -> Result<u64> {
        advance(self.start, u64::from(self.len))
    }

    fn prefix<const N: usize>(self, source: &mut dyn Source) -> Result<[u8; N]> {
        if usize::try_from(self.len).is_ok_and(|len| len < N) {
            return Err(Error::UnexpectedEof);
        }
        let mut buf = [0; N];
        source.read_exact_at(self.start, &mut buf)?;
        Ok(buf)
    }

    fn text(self, source: &mut dyn Source, tags: &mut dyn Tags) -> Result<()> {
        let name = match &self.id {
            b"NAME" | b"INAM" | b"TITL" => "TITLE",
            b"AUTH" | b"IART" => "ARTIST",
            b"IPRD" => "ALBUM",
            _ => return Ok(()),
        };
        // A display field can be skipped independently of the audio.
        if self.len <= 64 * 1024 {
            let mut bytes = Vec::new();
            resize_bytes(
                &mut bytes,
                usize::try_from(self.len).map_err(|_| Error::UnexpectedEof)?,
            )?;
            source.read_exact_at(self.start, &mut bytes)?;
            tags.text(name, &utf8_lossy(&bytes)?);
        }
        Ok(())
    }
}

// The size excludes the eight-byte header and the pad after an odd payload.
// Only expose chunks wholly inside their parent, including nested INFO lists.
fn chunks(
    source: &mut dyn Source,
    mut pos: u64,
    end: u64,
    size: Size,
    mut visit: impl FnMut(&mut dyn Source, Chunk) -> Result<()>,
) -> Result<()> {
    while end.saturating_sub(pos) >= 8 {
        let mut header = [0; 8];
        source.read_exact_at(pos, &mut header)?;
        let [a, b, c, d, e, f, g, h] = header;
        let chunk = Chunk {
            id: [a, b, c, d],
            start: advance(pos, 8)?,
            len: size([e, f, g, h]),
        };
        // A pipe-written WAVE data chunk can run to the end of its form.
        // No further chunks can follow it.
        if &chunk.id == b"data" && chunk.len == u32::MAX {
            return visit(source, chunk);
        }
        let next = chunk.end()?;
        if next > end {
            return Err(Error::UnexpectedEof);
        }
        visit(source, chunk)?;
        pos = advance(next, u64::from(chunk.len % 2))?;
    }
    Ok(())
}

/// Probe one mono or stereo WAVE, AIFF, or AIFF-C form at `offset`.
/// Embedded ID3v2 fields override native tags, regardless of chunk order.
///
/// # Errors
/// Rejects unsupported encodings, inconsistent layouts, and truncated samples.
pub fn open(source: &mut dyn Source, offset: u64, tags: &mut dyn Tags) -> Result<Track<Pcm>> {
    let mut header = [0; 12];
    source.read_exact_at(offset, &mut header)?;
    let wave = match (&header[..4], &header[8..]) {
        (b"RIFF", b"WAVE") => true,
        (b"FORM", b"AIFF" | b"AIFC") => false,
        _ => return Err(Error::Unsupported("pcm: unknown form")),
    };
    let size: Size = if wave {
        u32::from_le_bytes
    } else {
        u32::from_be_bytes
    };
    let len = size([header[4], header[5], header[6], header[7]]);
    // FFmpeg uses all ones for both sizes when writing to a pipe. A
    // recording saved from such a pipe still has a known physical end.
    let end = if wave && len == u32::MAX {
        source
            .byte_len()
            .ok_or(Error::Unsupported("wav: unknown file length"))?
    } else {
        let end = advance(advance(offset, 8)?, u64::from(len))?;
        end.min(source.byte_len().unwrap_or(end))
    };
    let mut layout = None;
    let mut samples = None;
    let mut embedded = None;
    chunks(source, advance(offset, 12)?, end, size, |source, chunk| {
        match (&chunk.id, wave) {
            (b"fmt ", true) if layout.is_none() => layout = Some((wav(source, chunk)?, None)),
            (b"COMM", false) if layout.is_none() => {
                let (decoder, frames) = aiff(source, chunk, &header[8..] == b"AIFC")?;
                layout = Some((decoder, Some(frames)));
            }
            (b"data", true) if samples.is_none() => {
                let stop = if chunk.len == u32::MAX {
                    end
                } else {
                    chunk.end()?
                };
                samples = Some((chunk.start, stop));
            }
            (b"SSND", false) if samples.is_none() => {
                // SSND starts with the byte offset and block size. The offset
                // counts from the end of those two fields, not the chunk header.
                let bytes = chunk.prefix::<8>(source)?;
                let skip = size([bytes[0], bytes[1], bytes[2], bytes[3]]);
                let start = advance(advance(chunk.start, 8)?, u64::from(skip))?;
                samples = Some((start, chunk.end()?));
            }
            (b"ID3 " | b"id3 ", _) => embedded = Some(chunk),
            (b"LIST", true) if chunk.len >= 4 && &chunk.prefix::<4>(source)? == b"INFO" => {
                chunks(
                    source,
                    advance(chunk.start, 4)?,
                    chunk.end()?,
                    size,
                    |source, field| field.text(source, tags),
                )?;
            }
            (b"NAME" | b"AUTH", false) => chunk.text(source, tags)?,
            _ => (),
        }
        Ok(())
    })?;
    let (decoder, declared) = layout.ok_or(Error::DecodeError("pcm: missing sample layout"))?;
    let (start, end) = samples.ok_or(Error::DecodeError("pcm: missing audio"))?;
    let bytes = end.checked_sub(start).ok_or(Error::UnexpectedEof)?;
    let stride = u64::try_from(decoder.frame_bytes().get()).map_err(|_| Error::UnexpectedEof)?;
    let available = bytes.checked_div(stride).ok_or(Error::UnexpectedEof)?;
    // COMM is authoritative even when the last SSND block has fill bytes.
    let frames = declared.unwrap_or(available);
    if frames > available || (wave && !bytes.is_multiple_of(stride)) {
        return decode_error("pcm: incomplete sample data");
    }
    if let Some(tag) = embedded {
        // Optional, malformed metadata must not hide playable samples.
        let _ = id3::read(source, tag.start, Some(tag.end()?), tags);
    }
    Ok(Track {
        reader: Pcm {
            decoder,
            offset: start,
            remaining: frames,
        },
        spec: decoder.spec(),
        frames: Some(frames),
        extra: Vec::new(),
    })
}

fn audio_spec(channels: u16, rate: u32) -> Result<AudioSpec> {
    if !(1..=2).contains(&channels) {
        return Err(Error::Unsupported("pcm: expected mono or stereo"));
    }
    Ok(AudioSpec {
        channels: usize::from(channels),
        rate,
    })
}

fn wav(source: &mut dyn Source, chunk: Chunk) -> Result<PcmFrameDecoder> {
    let bytes = chunk.prefix::<16>(source)?;
    let tag = u16::from_le_bytes([bytes[0], bytes[1]]);
    let channels = u16::from_le_bytes([bytes[2], bytes[3]]);
    let rate = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let align = u16::from_le_bytes([bytes[12], bytes[13]]);
    let bits = u16::from_le_bytes([bytes[14], bytes[15]]);
    // Validate the wire channel count before doing any layout arithmetic.
    // PcmFrameDecoder computes the only stride, with checked multiplication.
    let spec = audio_spec(channels, rate)?;
    let (tag, precision) = if tag == 0xfffe {
        let ext = chunk.prefix::<40>(source)?;
        let size = u16::from_le_bytes([ext[16], ext[17]]);
        if size < 22 || u32::from(size) > chunk.len.saturating_sub(18) {
            return decode_error("wav: invalid extension size");
        }
        let valid = u16::from_le_bytes([ext[18], ext[19]]);
        // KSDATAFORMAT_SUBTYPE_* GUIDs embed the original format tag
        // in the low word. Check the namespace before interpreting that word.
        let tag = u16::from_le_bytes([ext[24], ext[25]]);
        if ext[26..] != [0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113] {
            return Err(Error::Unsupported("wav: unknown subformat"));
        }
        (tag, valid)
    } else {
        (tag, bits)
    };
    let format = match (tag, bits) {
        (1, 8) => PcmFormat::U8,
        (1, 16) => PcmFormat::S16Le,
        (1, 24) => PcmFormat::S24Le,
        (1, 32) => PcmFormat::S32Le,
        (3, 32) => PcmFormat::F32Le,
        (3, 64) => PcmFormat::F64Le,
        (6, 8) => PcmFormat::ALaw,
        (7, 8) => PcmFormat::MuLaw,
        _ => return Err(Error::Unsupported("wav: unsupported sample format")),
    };
    let valid = (precision != 0).then_some(u32::from(precision));
    let decoder = PcmFrameDecoder::try_new(format, spec, valid)?;
    if decoder.frame_bytes().get() != usize::from(align) {
        return decode_error("wav: invalid block alignment");
    }
    Ok(decoder)
}

fn aiff(source: &mut dyn Source, chunk: Chunk, compressed: bool) -> Result<(PcmFrameDecoder, u64)> {
    let bytes = chunk.prefix::<18>(source)?;
    let channels = u16::from_be_bytes([bytes[0], bytes[1]]);
    let frames = u32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]);
    let bits = u16::from_be_bytes([bytes[6], bytes[7]]);

    // AIFF stores Hz in an 80-bit extended float. Its explicit integer bit
    // has weight 2^(exponent - 16383), leaving 63 fractional bits. Positive
    // rates that fit u32 therefore have unbiased exponents from 0 to 31.
    let exponent = u16::from_be_bytes([bytes[8], bytes[9]]);
    let significand = u64::from_be_bytes(bytes[10..].try_into().map_err(|_| Error::UnexpectedEof)?);
    if !(16383..=16414).contains(&exponent) || significand >> 63 != 1 {
        return decode_error("aiff: invalid sample rate");
    }
    let shift = 16446_u16.saturating_sub(exponent);
    let rate = u32::try_from(significand >> shift).map_err(|_| Error::UnexpectedEof)?;
    let spec = audio_spec(channels, rate)?;

    let kind = if compressed {
        let buf = chunk.prefix::<22>(source)?;
        [buf[18], buf[19], buf[20], buf[21]].map(|b| b.to_ascii_lowercase())
    } else {
        *b"none"
    };
    let format = match (&kind, bits) {
        (b"none", 1..=8) => PcmFormat::S8,
        (b"none", 9..=16) | (b"twos", 16) => PcmFormat::S16Be,
        (b"none", 17..=24) | (b"in24", 24) => PcmFormat::S24Be,
        (b"none", 25..=32) | (b"in32", 32) => PcmFormat::S32Be,
        (b"raw ", 8) => PcmFormat::U8,
        (b"sowt", 16) => PcmFormat::S16Le,
        (b"sowt", 24) => PcmFormat::S24Le,
        (b"sowt" | b"23ni", 32) => PcmFormat::S32Le,
        (b"fl32", 32) => PcmFormat::F32Be,
        (b"fl64", 64) => PcmFormat::F64Be,
        (b"alaw", 16) => PcmFormat::ALaw,
        (b"ulaw", 16) => PcmFormat::MuLaw,
        _ => return Err(Error::Unsupported("aiff: unsupported sample format")),
    };
    Ok((
        PcmFrameDecoder::try_new(format, spec, Some(u32::from(bits)))?,
        u64::from(frames),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    #[derive(Default)]
    struct Fields {
        title: String,
        artist: String,
        album: String,
    }

    impl Tags for Fields {
        fn text(&mut self, name: &str, value: &str) {
            match name {
                "TITLE" => self.title = value.into(),
                "ARTIST" => self.artist = value.into(),
                "ALBUM" => self.album = value.into(),
                _ => (),
            }
        }
    }

    fn chunk(id: &[u8; 4], data: &[u8], size: fn(u32) -> [u8; 4]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.extend(size(u32::try_from(data.len()).expect("small chunk")));
        bytes.extend(data);
        if data.len() % 2 == 1 {
            bytes.push(0);
        }
        bytes
    }

    fn wave(format: &[u8], samples: &[u8]) -> Vec<u8> {
        let mut form = b"WAVE".to_vec();
        form.extend(chunk(b"fmt ", format, u32::to_le_bytes));
        form.extend(chunk(b"data", samples, u32::to_le_bytes));
        chunk(b"RIFF", &form, u32::to_le_bytes)
    }

    const MONO: &[u8; 16] = b"\x01\0\x01\0\x44\xac\0\0\x88\x58\x01\0\x02\0\x10\0";
    const COMM: &[u8; 18] = b"\0\x01\0\0\0\x01\0\x10\x40\x0e\xac\x44\0\0\0\0\0\0";

    #[test]
    fn rejects_invalid_channels_before_frame_arithmetic() {
        for channels in [0_u16, 3, 32_769, u16::MAX] {
            let mut format = *MONO;
            format[2..4].copy_from_slice(&channels.to_le_bytes());
            // Even a plausible alignment cannot turn a large count into mono.
            let bytes = wave(&format, &[0, 0]);
            assert!(matches!(
                open(&mut bytes.as_slice(), 0, &mut Fields::default()),
                Err(Error::Unsupported("pcm: expected mono or stereo"))
            ));
        }
        let mut format = *MONO;
        format[12] = 1;
        for bytes in [
            wave(&format, &[0, 0]),
            wave(MONO, &[0]),
            wave(&MONO[..15], &[0, 0]),
        ] {
            assert!(open(&mut bytes.as_slice(), 0, &mut Fields::default()).is_err());
        }
    }

    #[test]
    fn pipe_written_wave_uses_the_actual_file_length() -> Result<()> {
        let mut file = wave(MONO, &[1, 2, 3, 4]);
        file[4..8].fill(0xff);
        file[40..44].fill(0xff);
        let track = open(&mut file.as_slice(), 0, &mut Fields::default())?;
        assert_eq!(track.frames, Some(2));
        file.pop();
        assert!(open(&mut file.as_slice(), 0, &mut Fields::default()).is_err());
        Ok(())
    }

    #[test]
    fn extensible_wave_uses_the_container_width_for_packet_boundaries() -> Result<()> {
        let mut format = MONO.to_vec();
        format[..2].copy_from_slice(&0xfffe_u16.to_le_bytes());
        format.extend([22, 0, 12, 0, 4, 0, 0, 0]);
        format.extend([1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
        let bytes = wave(&format, &[0x30, 0x12, 0, 0x80]);
        let mut track = open(&mut bytes.as_slice(), 0, &mut Fields::default())?;
        assert_eq!(track.frames, Some(2));
        let mut packet = Vec::new();
        assert_eq!(
            track.reader.next(&mut bytes.as_slice(), &mut packet)?,
            Some(Trim::default())
        );
        let mut output = [0; 2];
        track.reader.decoder().decode_into(&packet, &mut output)?;
        assert_eq!(output, [0x1230, i16::MIN]);
        format[18] = 17;
        assert!(
            open(
                &mut wave(&format, &[0, 0]).as_slice(),
                0,
                &mut Fields::default()
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn trailing_tags_and_padding_stay_out_of_the_pcm() -> Result<()> {
        for wave in [true, false] {
            let size = if wave {
                u32::to_le_bytes
            } else {
                u32::to_be_bytes
            };
            let mut form = if wave { b"WAVE" } else { b"AIFF" }.to_vec();
            if wave {
                form.extend(chunk(b"fmt ", MONO, size));
                form.extend(chunk(b"data", &[1, 2], size));
            } else {
                form.extend(chunk(b"COMM", COMM, size));
                // One offset byte before the sample, and two fill bytes after it.
                form.extend(chunk(
                    b"SSND",
                    &[0, 0, 0, 1, 0, 0, 0, 0, 9, 1, 2, 8, 8],
                    size,
                ));
            }
            let id3 = b"ID3\x03\0\0\0\0\0\x10TIT2\0\0\0\x06\0\0\0Fresh";
            form.extend(chunk(b"id3 ", id3, size));
            if wave {
                let mut info = b"INFO".to_vec();
                info.extend(chunk(b"INAM", b"Old", size));
                info.extend(chunk(b"IART", b"Ada", size));
                info.extend(chunk(b"IPRD", b"Live", size));
                form.extend(chunk(b"LIST", &info, size));
            } else {
                form.extend(chunk(b"NAME", b"Old", size));
                form.extend(chunk(b"AUTH", b"Ada", size));
            }
            let file = chunk(if wave { b"RIFF" } else { b"FORM" }, &form, size);
            let mut tags = Fields::default();
            let mut track = open(&mut file.as_slice(), 0, &mut tags)?;
            assert_eq!(track.spec.rate, 44_100);
            assert_eq!(track.frames, Some(1));
            assert_eq!(tags.title, "Fresh");
            assert_eq!(tags.artist, "Ada");
            assert_eq!(tags.album, if wave { "Live" } else { "" });
            let mut packet = Vec::new();
            assert!(
                track
                    .reader
                    .next(&mut file.as_slice(), &mut packet)?
                    .is_some()
            );
            assert_eq!(packet, [1, 2]);
            assert!(
                track
                    .reader
                    .next(&mut file.as_slice(), &mut packet)?
                    .is_none()
            );
        }
        Ok(())
    }
}
