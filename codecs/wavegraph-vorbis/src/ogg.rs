// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Read one Ogg Vorbis logical stream. Page lacing and stream selection
//! follow RFC 3533 sections 4 and 6. As in Symphonia's Vorbis mapper,
//! the decoder receives the identification and setup packets together,
//! while the comment packet goes only to the metadata sink.

use crate::{VorbisFrameDecoder, compact::setup_payload, headers::read_ident_header};
use alloc::vec::Vec;
use wavegraph_codec::container::{PacketReader, Source, Tags, Track, Trim, ogg::Stream, xiph};
use wavegraph_codec::{AudioSpec, Error, Result, decode_error};

/// Cursor over one Vorbis stream in a possibly multiplexed Ogg file.
#[derive(Debug)]
pub struct Ogg {
    stream: Stream,
    timing: Option<Timing>,
}

/// Read the three Vorbis headers. Split the returned extra data at byte 30
/// for [`VorbisFrameDecoder::try_new_owned`]. Pass that decoder to
/// [`Ogg::configure`] before reading audio. The final granule gives a
/// duration estimate on seekable files. Packet trimming works independently
/// of this estimate and also works on sequential sources.
///
/// # Errors
/// Reports invalid pages, incomplete headers, oversized packets, unsupported
/// audio formats, or source errors.
pub fn open(source: &mut dyn Source, offset: u64, tags: &mut dyn Tags) -> Result<Track<Ogg>> {
    // Vorbis I, section A.2. A Vorbis stream begins with a page
    // containing just its identification packet. Other logical streams
    // can have their own beginning-of-stream pages before it.
    let (mut stream, (id, header)) = Stream::open(source, offset, |packet| {
        let id = read_ident_header(packet).ok()?;
        let header: [u8; 30] = packet.try_into().ok()?;
        (id.n_channels <= 2).then_some((id, header))
    })?;

    let mut packet = Vec::new();
    if stream.next(source, &mut packet)?.is_none() {
        return Err(Error::UnexpectedEof);
    }
    let comments = packet
        .strip_prefix(b"\x03vorbis")
        .ok_or(Error::DecodeError("vorbis: missing comments"))?;
    let framing = xiph::comments(comments, tags)?;
    if framing.first().is_none_or(|b| b & 1 == 0) {
        return decode_error("vorbis: missing comment framing bit");
    }
    if stream.next(source, &mut packet)?.is_none() {
        return Err(Error::UnexpectedEof);
    }
    setup_payload(&packet)?;
    // The stream bounds the setup packet. Reserve once for both headers.
    let len = header
        .len()
        .checked_add(packet.len())
        .ok_or(Error::LimitError("vorbis: setup too large"))?;
    let mut extra = crate::try_buffer(len)?;
    extra.extend_from_slice(&header);
    extra.extend_from_slice(&packet);

    let frames = stream.last_granule(source)?;
    let reader = Ogg {
        stream,
        timing: None,
    };
    Ok(Track {
        reader,
        spec: AudioSpec {
            rate: id.sample_rate,
            channels: usize::from(id.n_channels),
        },
        frames,
        extra,
    })
}

impl Ogg {
    /// Bind granule timing to the mode table of this stream's decoder
    /// without parsing setup twice or retaining a reference to the decoder.
    ///
    /// # Errors
    /// Reports repeated configuration or an unrepresentable block size.
    pub fn configure<const C: usize>(&mut self, decoder: &VorbisFrameDecoder<'_, C>) -> Result<()> {
        if self.timing.is_some() {
            return decode_error("ogg: timing already configured");
        }
        // Vorbis I section 4.3.1. Every even first byte can denote an
        // audio packet. The decoder resolves the variable-width mode field.
        // Zero marks a reserved mode, since legal blocks have at least 64 samples.
        let mut blocks = [0; 128];
        for (i, block) in blocks.iter_mut().enumerate() {
            let first = u8::try_from(i).map_err(|_| Error::UnexpectedEof)? << 1;
            if let Ok(n) = decoder.block_size(first) {
                *block = u16::try_from(n).map_err(|_| Error::LimitError("vorbis: block size"))?;
            }
        }
        self.timing = Some(Timing {
            blocks,
            previous: None,
            position: 0,
            skip: 0,
        });
        Ok(())
    }
}

impl PacketReader for Ogg {
    fn next(&mut self, source: &mut dyn Source, packet: &mut Vec<u8>) -> Result<Option<Trim>> {
        let timing = self.timing.as_mut().ok_or(Error::DecodeError(
            "ogg: configure timing before reading audio",
        ))?;
        if self.stream.next(source, packet)?.is_none() {
            return Ok(None);
        }
        let current = timing.block(packet)?;
        if let Some(previous) = timing.previous.replace(current) {
            return timing.trim(previous, current, &self.stream).map(Some);
        }
        // The first packet primes the decoder and produces no samples.
        timing.origin(current, &self.stream)?;
        Ok(Some(Trim::default()))
    }
}

#[derive(Debug)]
struct Timing {
    blocks: [u16; 128],
    previous: Option<u16>,
    position: u64,
    skip: u64,
}

// Vorbis I section 4.3. Two lapped blocks contribute samples between
// their centres. Each contributes one quarter of its transform length.
fn duration(previous: u16, current: u16) -> u64 {
    (u64::from(previous) + u64::from(current)) / 4
}

impl Timing {
    fn block(&self, packet: &[u8]) -> Result<u16> {
        let &first = packet.first().ok_or(Error::UnexpectedEof)?;
        let block = self.blocks[usize::from(first >> 1)];
        if first & 1 != 0 || block == 0 {
            return decode_error("vorbis: expected audio mode");
        }
        Ok(block)
    }

    fn origin(&mut self, mut prev: u16, stream: &Stream) -> Result<()> {
        // Vorbis I section A.2. The granule timestamps the last packet
        // completed on this page. Count all completed packets after the
        // primer without consuming them. On a single audio page excess
        // samples are trailing padding, so assume the start is zero.
        if stream.is_last_page() {
            return Ok(());
        }
        let mut frames = 0;
        for packet in stream.remaining_packets() {
            let block = self.block(packet)?;
            frames += duration(prev, block);
            prev = block;
        }
        // The first sample's time is granule - frames. A negative
        // origin means leading samples to discard, a positive origin
        // means later granules already include a time offset.
        let granule = stream
            .granule()
            .ok_or(Error::DecodeError("ogg: missing granule"))?;
        self.skip = frames.saturating_sub(granule);
        self.position = granule.saturating_sub(frames);
        Ok(())
    }

    fn trim(&mut self, previous: u16, current: u16, stream: &Stream) -> Result<Trim> {
        let frames = duration(previous, current);
        let start = frames.min(self.skip);
        self.skip -= start;

        // A final granule can cut through a packet or exclude several
        // whole packets. Discard only the excess within this packet.
        let valid = frames - start;
        self.position = self
            .position
            .checked_add(valid)
            .ok_or(Error::DecodeError("ogg: duration overflow"))?;
        let granule = stream
            .granule()
            .ok_or(Error::DecodeError("ogg: missing granule"))?;
        let end = self.position.saturating_sub(granule).min(valid);
        if end != 0 && !stream.is_last_page() {
            return decode_error("ogg: inconsistent granule");
        }
        Ok(Trim { start, end })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTINUED: u8 = 1;
    const BOS: u8 = 2;
    const EOS: u8 = 4;

    struct NoTags;
    impl Tags for NoTags {
        fn text(&mut self, _: &str, _: &str) {}
    }

    fn page(out: &mut Vec<u8>, number: u8, flags: u8, granule: u64, laces: &[u8], body: &[u8]) {
        let mut header = [0; 27];
        header[..4].copy_from_slice(b"OggS");
        header[5] = flags;
        header[6..14].copy_from_slice(&granule.to_le_bytes());
        header[18] = number;
        header[26] = u8::try_from(laces.len()).expect("short fixture");
        // Generate the test page CRC independently, one bit at a time.
        let mut checksum = 0u32;
        for &b in header.iter().chain(laces).chain(body) {
            checksum ^= u32::from(b) << 24;
            for _ in 0..8 {
                checksum = (checksum << 1) ^ if checksum >> 31 != 0 { 0x04c1_1db7 } else { 0 };
            }
        }
        header[22..26].copy_from_slice(&checksum.to_le_bytes());
        out.extend(header);
        out.extend(laces);
        out.extend(body);
    }

    // Repackage the existing stereo decoder fixture. Put the comment
    // and the first 255 setup bytes on one page to force continuation.
    fn stream(single: bool) -> Vec<u8> {
        let data = include_bytes!("../tests/data/impulses.bin");
        let mut out = Vec::new();
        page(&mut out, 0, BOS, 0, &[30], &data[2..32]);
        let setup = &data[34..3866];
        let mut comments = b"\x03vorbis\0\0\0\0\0\0\0\0\x01".to_vec();
        comments.extend(&setup[..255]);
        page(&mut out, 1, 0, 0, &[16, 255], &comments);
        let mut laces = [255; 15];
        laces[14] = 7;
        page(&mut out, 2, CONTINUED, 0, &laces, &setup[255..]);

        // Four short blocks prime the overlap and emit 3 x 128 frames.
        let first = [&data[3868..3936], &data[3938..3999]].concat();
        let second = [&data[4001..4072], &data[4074..]].concat();
        if single {
            page(
                &mut out,
                3,
                EOS,
                120,
                &[68, 61, 71, 66],
                &[first, second].concat(),
            );
        } else {
            page(&mut out, 3, 0, 113, &[68, 61], &first);
            page(&mut out, 4, EOS, 300, &[71, 66], &second);
        }
        out
    }

    #[test]
    fn trim_before_resampling_including_whole_packets() -> Result<()> {
        for (single, expected, trims) in [
            (false, 300, [(0, 0), (15, 0), (0, 0), (0, 69)]),
            (true, 120, [(0, 0), (0, 8), (0, 128), (0, 128)]),
        ] {
            let bytes = stream(single);
            let mut source = bytes.as_slice();
            let mut track = open(&mut source, 0, &mut NoTags)?;
            assert_eq!(track.frames, Some(expected));
            let (id, setup) = track.extra.split_at(30);
            let mut decoder = VorbisFrameDecoder::<4>::try_new_owned(id, setup)?;
            let mut packet = Vec::new();
            assert!(track.reader.next(&mut source, &mut packet).is_err());
            track.reader.configure(&decoder)?;
            let [mut left, mut right] = [[0.; 128]; 2];
            let mut frames = 0;
            for (start, end) in trims {
                assert_eq!(
                    track.reader.next(&mut source, &mut packet)?,
                    Some(Trim { start, end })
                );
                let n = decoder.decode_into(&packet, &mut [&mut left, &mut right])?;
                frames += u64::try_from(n).map_err(|_| Error::UnexpectedEof)? - start - end;
            }
            assert_eq!(frames, expected);
            assert!(track.reader.next(&mut source, &mut packet)?.is_none());
        }
        Ok(())
    }

    #[test]
    fn checksum_and_truncation() {
        let mut bytes = stream(false);
        assert!(open(&mut &bytes[..58], 0, &mut NoTags).is_err());
        bytes[55] ^= 1;
        assert!(matches!(
            open(&mut bytes.as_slice(), 0, &mut NoTags),
            Err(Error::DecodeError("ogg: invalid page checksum"))
        ));
    }
}
