// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ISO base media audio demultiplexing for MPEG audio, FLAC, Apple
//! Lossless, and QuickTime PCM.
//! Adapted from Symphonia's ISO MP4 reader and WaveGraph DJFM's M4A
//! reader. ISO/IEC 14496-12 sections 8.7 and 8.8 describe how the movie
//! and fragment tables locate packets within media data boxes.
//!
//! The caller checks each candidate configuration with its enabled
//! decoders. Only the selected track's packet sizes and chunk offsets are
//! retained, one segment at a time. As in the original desktop loader,
//! playback follows the full decoded PCM timeline, including AAC encoder
//! priming and padding. Movie edit lists do not change that timeline.

use super::{PacketReader, Source, Tags, Track, Trim};
use crate::{AudioSpec, Error, PcmFormat, Result, decode_error, unsupported_error};
use alloc::{collections::VecDeque, vec::Vec};

mod metadata;
mod sample;
mod tables;

const LIMIT: Error = Error::LimitError("mp4: implementation limit exceeded");
const MALFORMED: Error = Error::DecodeError("mp4: inconsistent box or table");

/// Encoding of one MP4 audio sample entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Codec {
    /// MPEG-4 audio with an AudioSpecificConfig.
    Aac,
    /// Apple Lossless with an ALAC magic cookie.
    Alac,
    /// Native FLAC packets with a STREAMINFO configuration.
    Flac,
    /// Layer III packets with the sample entry's rate and channel count.
    Mp3(AudioSpec),
    /// QuickTime interleaved PCM with its sample encoding and byte order.
    Pcm(AudioSpec, PcmFormat),
}

// A cursor never extends beyond its immediate parent. Reading box headers
// and splitting payloads use the same checked transition, including when a
// 64-bit extended size is present.
#[derive(Clone, Copy, Debug)]
struct Span {
    start: u64,
    end: u64,
}

impl Span {
    fn len(self) -> u64 {
        self.end.saturating_sub(self.start)
    }

    fn take(&mut self, size: u64) -> Result<Self> {
        let start = self.start;
        let end = start
            .checked_add(size)
            .filter(|&n| n <= self.end)
            .ok_or(MALFORMED)?;
        self.start = end;
        Ok(Self { start, end })
    }

    fn read<const N: usize>(&mut self, source: &mut dyn Source) -> Result<[u8; N]> {
        let bytes = self.take(u64::try_from(N).map_err(|_| LIMIT)?)?;
        let mut data = [0; N];
        source.read_exact_at(bytes.start, &mut data)?;
        Ok(data)
    }

    fn word(&mut self, source: &mut dyn Source) -> Result<u32> {
        Ok(u32::from_be_bytes(self.read(source)?))
    }

    fn load(self, source: &mut dyn Source, limit: u64) -> Result<Vec<u8>> {
        if self.len() > limit {
            return Err(LIMIT);
        }
        let n = usize::try_from(self.len()).map_err(|_| LIMIT)?;
        let mut data = Vec::new();
        data.try_reserve_exact(n).map_err(|_| LIMIT)?;
        data.resize(n, 0);
        source.read_exact_at(self.start, &mut data)?;
        Ok(data)
    }

    // ISO/IEC 14496-12 section 4.2. Box size includes the header.
    // Zero consumes the remainder and one introduces a 64-bit size.
    fn next(&mut self, source: &mut dyn Source) -> Result<Option<([u8; 4], Self)>> {
        if self.start == self.end {
            return Ok(None);
        }
        let full = self.len();
        let size = self.word(source)?;
        let name = self.read(source)?;
        let (size, header) = match size {
            0 => (full, 8),
            1 => (u64::from_be_bytes(self.read(source)?), 16),
            n => (u64::from(n), 8),
        };
        let body = self.take(size.checked_sub(header).ok_or(MALFORMED)?)?;
        Ok(Some((name, body)))
    }

    fn find(mut self, source: &mut dyn Source, name: &[u8; 4]) -> Result<Option<Self>> {
        while let Some((kind, body)) = self.next(source)? {
            if &kind == name {
                return Ok(Some(body));
            }
        }
        Ok(None)
    }

    fn child(self, source: &mut dyn Source, name: &[u8; 4]) -> Result<Self> {
        self.find(source, name)?.ok_or(MALFORMED)
    }
}

#[derive(Debug)]
struct Chunk {
    offset: u64,
    count: u32,
    // Zero means each packet length comes from the segment's size table.
    fixed: u32,
}

#[derive(Debug, Default)]
struct Segment {
    chunks: VecDeque<Chunk>,
    sizes: VecDeque<u32>,
}

#[derive(Clone, Copy, Debug)]
struct Fragment {
    anchor: u64,
    body: Span,
}

#[derive(Clone, Copy, Debug)]
struct Defaults {
    id: u32,
    size: u32,
}

/// Packet cursor for a single audio track in a seekable MP4 file.
#[derive(Debug)]
pub struct Mp4 {
    media: Vec<Span>,
    segment: Segment,
    fragments: VecDeque<Fragment>,
    defaults: Option<Defaults>,
    pcm_stride: Option<u32>,
}

impl PacketReader for Mp4 {
    fn next(&mut self, source: &mut dyn Source, packet: &mut Vec<u8>) -> Result<Option<Trim>> {
        // A fragment may contain only video or another audio track.
        while self.segment.chunks.is_empty() {
            let Some(fragment) = self.fragments.front() else {
                return Ok(None);
            };
            self.segment = fragment.samples(source, self.defaults.ok_or(MALFORMED)?)?;
            self.fragments.pop_front();
        }
        let chunk = self.segment.chunks.front_mut().ok_or(MALFORMED)?;
        let size = if chunk.fixed == 0 {
            *self.segment.sizes.front().ok_or(MALFORMED)?
        } else {
            chunk.fixed
        };

        // A QuickTime PCM sample usually holds just one interleaved
        // frame. Batch consecutive fixed-size samples within this chunk,
        // checking that each contains a whole number of frames.
        let count = if let Some(stride) = self.pcm_stride {
            if !size.is_multiple_of(stride) {
                return decode_error("mp4: partial PCM frame");
            }
            if chunk.fixed == stride {
                chunk.count.min(2048)
            } else {
                1
            }
        } else {
            1
        };
        let size = size.checked_mul(count).ok_or(LIMIT)?;

        // Offsets are absolute file positions. A packet may not start in
        // metadata or cross the end of its media data box. Check all three
        // bounds (file, box, and packet limit) before resizing the buffer.
        let index = self.media.partition_point(|m| m.end <= chunk.offset);
        let media = self.media.get(index).ok_or(MALFORMED)?;
        let end = chunk.offset.checked_add(u64::from(size)).ok_or(MALFORMED)?;
        if size == 0 || chunk.offset < media.start || end > media.end {
            return Err(MALFORMED);
        }
        if size > 1024 * 1024 {
            return Err(LIMIT);
        }
        let len = usize::try_from(size).map_err(|_| LIMIT)?;
        packet.clear();
        packet.try_reserve(len).map_err(|_| LIMIT)?;
        packet.resize(len, 0);
        source.read_exact_at(chunk.offset, packet)?;

        // Commit offset, size, and sample count together. A transient
        // read failure leaves the same access unit available for retry.
        if chunk.fixed == 0 {
            self.segment.sizes.pop_front();
        }
        chunk.offset = end;
        chunk.count = chunk.count.checked_sub(count).ok_or(MALFORMED)?;
        if chunk.count == 0 {
            self.segment.chunks.pop_front();
        }
        Ok(Some(Trim::default()))
    }
}

/// Find the first playable mono or stereo track and read its display tags.
/// Start at the first box after any external tags. The callback should
/// validate the decoder configuration and return [`Error::Unsupported`]
/// for disabled codecs so later tracks can be considered.
///
/// Each track must have one sample description. The reader accepts
/// at most 4,194,304 rows per sample table and 1 MiB per audio packet.
/// Fixed-size PCM counts frames without a separate row for each one.
/// Text over 64 KiB and pictures over 16 MiB are skipped.
///
/// # Errors
/// Returns an error on I/O failure, invalid box or sample tables, an
/// unknown source length, or a lack of supported audio tracks.
pub fn open(
    source: &mut dyn Source,
    offset: u64,
    tags: &mut dyn Tags,
    mut check: impl FnMut(Codec, &[u8]) -> Result<AudioSpec>,
) -> Result<(Codec, Track<Mp4>)> {
    let end = source
        .byte_len()
        .ok_or(Error::Unsupported("mp4: file length required"))?;
    let mut root = Span { start: offset, end };
    let mut movie = None;
    let mut media = Vec::new();
    let mut fragments = VecDeque::new();

    // Index top-level extents without loading any compressed audio. The
    // movie can come before or after the media it describes.
    while root.start < end {
        let anchor = root.start;
        let (kind, body) = root.next(source)?.ok_or(MALFORMED)?;
        if media.len() >= 262_144 || fragments.len() >= 262_144 {
            return Err(LIMIT);
        }
        match &kind {
            b"moov" => movie = Some(body),
            b"mdat" => media.push(body),
            b"moof" => fragments.push_back(Fragment { anchor, body }),
            _ => (),
        }
    }
    if media.is_empty() {
        return decode_error("mp4: missing media data");
    }
    let movie = movie.ok_or(MALFORMED)?;
    let mut children = movie;
    while let Some((kind, track)) = children.next(source)? {
        if &kind != b"trak" {
            continue;
        }
        let mdia = track.child(source, b"mdia")?;
        if let Some(mut handler) = mdia.find(source, b"hdlr")? {
            handler.take(8)?;
            if &handler.read::<4>(source)? != b"soun" {
                continue;
            }
        }
        let table = mdia.child(source, b"minf")?.child(source, b"stbl")?;
        let Some((codec, extra)) = sample::description(source, table)? else {
            continue;
        };
        // Some MP4 writers put placeholder rates and channel counts in
        // the sample entry. The decoder configuration is authoritative.
        let spec = match check(codec, &extra) {
            Ok(spec) if spec.rate > 0 && matches!(spec.channels, 1 | 2) => spec,
            Ok(_) | Err(Error::Unsupported(_)) => continue,
            Err(error) => return Err(error),
        };
        let pcm_stride = if let Codec::Pcm(declared, format) = codec {
            if declared != spec {
                return decode_error("mp4: PCM layout changed during selection");
            }
            let bytes = format.layout().0.checked_mul(spec.channels).ok_or(LIMIT)?;
            Some(u32::try_from(bytes).map_err(|_| LIMIT)?)
        } else {
            None
        };
        let defaults = if fragments.is_empty() {
            None
        } else {
            Some(Defaults::read(source, movie, track)?)
        };
        let (segment, frames) = Segment::read(source, table, mdia, spec)?;
        if segment.chunks.is_empty() && fragments.is_empty() {
            continue;
        }
        metadata::read(source, movie, tags)?;
        metadata::read(source, track, tags)?;
        return Ok((
            codec,
            Track {
                spec,
                extra,
                frames: if fragments.is_empty() { frames } else { None },
                reader: Mp4 {
                    media,
                    segment,
                    fragments,
                    defaults,
                    pcm_stride,
                },
            },
        ));
    }
    unsupported_error("mp4: no supported mono or stereo track")
}

#[cfg(test)]
mod tests;
