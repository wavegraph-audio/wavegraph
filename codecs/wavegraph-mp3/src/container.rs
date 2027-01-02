// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Read MPEG Layer III audio packets. The Xing, Info, and VBRI layouts and
//! LAME delay convention follow Symphonia's MPEG audio demuxer. The same
//! header parser supplies packet sizes here and in the frame decoder.

use crate::{Mp3FrameInfo, common::FrameHeader};
use alloc::vec::Vec;
use wavegraph_codec::{
    AudioSpec, Error, Result,
    container::{PacketReader, Source, Tags, Track, Trim, id3::id3v1, resize_bytes},
};

/// A Layer III stream cursor. Decoder history includes priming and padding.
/// Apply each packet's trim to decoded PCM before resampling.
#[derive(Debug)]
pub struct Mp3 {
    offset: u64,
    end: Option<u64>,
    spec: AudioSpec,
    frames_per_packet: u64,
    first: Vec<u8>,
    delay: u64,
    playable: Option<u64>,
}

/// Inspect a stream at the offset following any leading ID3v2 tags.
/// For sources with a known length, offer ID3V1_TITLE, ID3V1_ARTIST, and
/// ID3V1_ALBUM as fallbacks for missing display fields.
///
/// # Errors
/// Returns an error on I/O failure or if no complete audio header and
/// packet can be found.
pub fn open(source: &mut dyn Source, offset: u64, tags: &mut dyn Tags) -> Result<Track<Mp3>> {
    let end = id3v1(source, offset, tags)?;
    let mut first = Vec::new();
    let mut pos = offset;
    let header = read_frame(source, &mut pos, end, &mut first, true)?
        .ok_or(Error::DecodeError("mp3: no complete Layer III frame"))?;
    let spec = header.info.spec;
    let frames_per_packet = u64::try_from(header.info.frames).map_err(|_| Error::UnexpectedEof)?;

    // A tag occupies a silent frame before the first audio packet. Without
    // a tag, retain that first packet so a forward-only source never rewinds.
    let mut delay = 0;
    let mut playable = None;
    let frames = if let Some(info) = timing(&header, &first) {
        first = Vec::new();
        let total = info
            .packets
            .and_then(|n| u64::from(n).checked_mul(frames_per_packet));
        if let Some(trim) = info.trim {
            delay = trim.start;
            playable = total.map(|n| n.saturating_sub(delay).saturating_sub(trim.end));
        }
        playable.or(total)
    } else {
        // A bitrate estimate is only a progress hint. Later VBR packets
        // can be much shorter, so never use it as a playback limit.
        end.and_then(|end| estimate(source, pos, end, header.info))
    };
    Ok(Track {
        reader: Mp3 {
            offset: pos,
            end,
            spec,
            frames_per_packet,
            first,
            delay,
            playable,
        },
        spec,
        frames,
        extra: Vec::new(),
    })
}

fn estimate(source: &mut dyn Source, mut pos: u64, end: u64, first: Mp3FrameInfo) -> Option<u64> {
    // Even a constant bitrate stream alternates packet lengths to represent
    // a fractional number of bytes per packet. Sample up to 16 headers as
    // in Symphonia, bounding the extra I/O before the first page.
    let start = pos.checked_sub(u64::try_from(first.frame_len).ok()?)?;
    let mut count = 1_u64;
    while count < 16 && end.saturating_sub(pos) >= 4 {
        let mut word = [0; 4];
        source.read_exact_at(pos, &mut word).ok()?;
        let info = Mp3FrameInfo::parse(word).ok()?;
        let next = pos.checked_add(u64::try_from(info.frame_len).ok()?)?;
        if info.spec != first.spec || next > end {
            break;
        }
        pos = next;
        count = count.checked_add(1)?;
    }
    // Divide total bytes by the measured mean packet size, then convert
    // complete packets to native PCM frames per channel.
    end.checked_sub(start)?
        .checked_mul(count)?
        .checked_div(pos.checked_sub(start)?)?
        .checked_mul(u64::try_from(first.frames).ok()?)
}

impl PacketReader for Mp3 {
    fn next(&mut self, source: &mut dyn Source, packet: &mut Vec<u8>) -> Result<Option<Trim>> {
        if !self.first.is_empty() {
            *packet = core::mem::take(&mut self.first);
        } else {
            loop {
                let Some(header) = read_frame(source, &mut self.offset, self.end, packet, false)?
                else {
                    return Ok(None);
                };
                if timing(&header, packet).is_none() {
                    if header.info.spec != self.spec {
                        return Err(Error::DecodeError("mp3: signal format changed"));
                    }
                    break;
                }
            }
        }
        // The 12-bit delay and padding fields can each span several
        // packets. Consume priming first, then the remaining audible frames.
        let start = self.delay.min(self.frames_per_packet);
        self.delay = self.delay.saturating_sub(start);
        let available = self.frames_per_packet.saturating_sub(start);
        let mut end = 0;
        if let Some(left) = &mut self.playable {
            end = available.saturating_sub(*left);
            *left = left.saturating_sub(available);
        }
        Ok(Some(Trim { start, end }))
    }
}

// Check the following sync word at open when the next header is available
// by offset. A different bitrate or padding bit is legal in the next packet.
fn read_frame(
    source: &mut dyn Source,
    pos: &mut u64,
    end: Option<u64>,
    packet: &mut Vec<u8>,
    first: bool,
) -> Result<Option<FrameHeader>> {
    // Bound resynchronization work per packet. ID3 tags have already
    // been skipped, so their size does not count against this budget.
    let mut raw = [0; 4];
    for at in *pos..pos.saturating_add(32 * 1024) {
        if end.is_some_and(|n| n.saturating_sub(at) < 4) {
            break;
        }
        match source.read_exact_at(at, &mut raw) {
            Err(Error::UnexpectedEof) => break,
            result => result?,
        }
        let Ok(header) = FrameHeader::parse(raw) else {
            continue;
        };
        let len = u64::try_from(header.info.frame_len).map_err(|_| Error::UnexpectedEof)?;
        let next = at.checked_add(len).ok_or(Error::UnexpectedEof)?;
        if end.is_some_and(|n| next > n) {
            continue;
        }
        if first && end.is_some_and(|n| n.saturating_sub(next) >= 4) {
            let mut sync = [0; 4];
            source.read_exact_at(next, &mut sync)?;
            if Mp3FrameInfo::parse(sync).map(|h| h.spec) != Ok(header.info.spec) {
                continue;
            }
        }
        resize_bytes(packet, header.info.frame_len)?;
        let (prefix, body) = packet
            .split_first_chunk_mut::<4>()
            .ok_or(Error::DecodeError("mp3: short frame"))?;
        *prefix = raw;
        source.read_exact_at(at.checked_add(4).ok_or(Error::UnexpectedEof)?, body)?;
        *pos = next;
        return Ok(Some(header));
    }
    Ok(None)
}

#[derive(Default)]
struct Timing {
    packets: Option<u32>,
    trim: Option<Trim>,
}

fn timing(header: &FrameHeader, frame: &[u8]) -> Option<Timing> {
    // Both tag offsets count from the end of the four-byte MPEG header,
    // even when a two-byte CRC precedes the zero-filled side information.
    let side = if header.has_crc { 6 } else { 4 };
    let xing = 4_usize.checked_add(header.side_info_len())?;
    let data = frame.get(xing..)?;
    if !data.starts_with(b"Xing") && !data.starts_with(b"Info") {
        if !frame.get(36..)?.starts_with(b"VBRI\0\x01")
            || !frame.get(side..36)?.iter().all(|&b| b == 0)
        {
            return None;
        }
        // VBRI v1 stores the packet count after the marker, version,
        // delay, quality, and stream length (14 bytes).
        return Some(Timing {
            packets: Some(u32::from_be_bytes(*frame.get(50..)?.first_chunk()?)),
            trim: None,
        });
    }
    if !frame.get(side..xing)?.iter().all(|&b| b == 0) {
        return None;
    }
    // Each Xing flag inserts one field before the optional LAME extension.
    let (flags, mut rest) = data.get(4..)?.split_first_chunk::<4>()?;
    let flags = u32::from_be_bytes(*flags);
    let mut info = Timing::default();
    if flags & 1 != 0 {
        let (count, tail) = rest.split_first_chunk()?;
        info.packets = Some(u32::from_be_bytes(*count));
        rest = tail;
    }
    for (flag, bytes) in [(2, 4), (4, 100), (8, 4)] {
        if flags & flag != 0 {
            rest = rest.get(bytes..)?;
        }
    }

    // LAME stores encoder delay and padding as two 12-bit counts in
    // bytes 21..24. Layer III synthesis shifts the signal by 528 samples
    // plus one for alignment, moving 529 samples from tail to head.
    if (rest.starts_with(b"LAME") || rest.starts_with(b"Lavf") || rest.starts_with(b"Lavc"))
        && let Some(&[a, b, c]) = rest.get(21..).and_then(<[_]>::first_chunk)
    {
        let counts = u64::from(u32::from_be_bytes([0, a, b, c]));
        info.trim = Some(Trim {
            start: (counts >> 12).saturating_add(529),
            end: (counts & 0xfff).saturating_sub(529),
        });
    }
    Some(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    #[derive(Default)]
    struct Artist(String);

    impl Tags for Artist {
        fn text(&mut self, name: &str, value: &str) {
            if name == "ID3V1_ARTIST" {
                self.0 = value.into();
            }
        }
    }

    #[test]
    fn headerless_duration_uses_the_mean_packet_length() -> Result<()> {
        let mut large = [0; 1044];
        large[..4].copy_from_slice(&[0xff, 0xfb, 0xe0, 0x00]);
        let mut small = [0; 417];
        small[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        let bytes = [large.as_slice(), &small].concat().repeat(16);
        let mut source = bytes.as_slice();
        let track = open(&mut source, 0, &mut Artist::default())?;
        assert_eq!(track.frames, Some(32 * 1152));
        Ok(())
    }

    #[test]
    fn lame_trim_crosses_packet_boundaries_and_ignores_the_crc_word() -> Result<()> {
        // MPEG-2 mono at 22,050 Hz and 64 kbit/s, 576 samples per packet.
        let mut frame = [0; 208];
        frame[..6].copy_from_slice(&[0xff, 0xf2, 0x80, 0xc0, 0x12, 0x34]);
        let mut tag = frame;
        tag[13..29].copy_from_slice(b"Info\0\0\0\x01\0\0\0\x06LAME");
        // 576 + 529 priming samples and 1106 - 529 padding samples.
        tag[46..49].copy_from_slice(&[0x24, 0x04, 0x52]);
        let mut bytes = tag.to_vec();
        bytes.extend(frame.repeat(6));
        let mut source = bytes.as_slice();
        let mut track = open(&mut source, 0, &mut Artist::default())?;
        assert_eq!(track.frames, Some(1774));
        let mut packet = Vec::new();
        for (start, end) in [(576, 0), (529, 0), (0, 0), (0, 0), (0, 1), (0, 576)] {
            let trim = track.reader.next(&mut source, &mut packet)?;
            assert_eq!(trim, Some(Trim { start, end }));
            assert_eq!(packet, frame);
        }
        assert_eq!(track.reader.next(&mut source, &mut packet)?, None);
        Ok(())
    }

    #[test]
    fn skips_junk_vbri_and_trailing_id3v1_but_retains_real_audio() -> Result<()> {
        let mut frame = [0; 417];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        let mut tag = frame;
        tag[36..42].copy_from_slice(b"VBRI\0\x01");
        tag[50..54].copy_from_slice(&1_u32.to_be_bytes());
        // A marker inside a packet with nonzero side information is not a tag.
        frame[4] = 1;
        frame[36..40].copy_from_slice(b"Xing");
        let mut legacy = [0; 128];
        legacy[..3].copy_from_slice(b"TAG");
        legacy[33..37].copy_from_slice(b"Ren\xe9");
        let bytes = [b"junk".as_slice(), &tag, &frame, &legacy].concat();
        let mut source = bytes.as_slice();
        let mut tags = Artist::default();
        let mut track = open(&mut source, 0, &mut tags)?;
        assert_eq!(tags.0, "Ren\u{e9}");
        assert_eq!(track.frames, Some(1152));
        let mut packet = Vec::new();
        assert_eq!(
            track.reader.next(&mut source, &mut packet)?,
            Some(Trim::default())
        );
        assert_eq!(packet, frame);
        assert_eq!(track.reader.next(&mut source, &mut packet)?, None);
        Ok(())
    }
}
