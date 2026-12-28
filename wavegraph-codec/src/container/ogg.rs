// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Select one logical stream from an Ogg file and reconstruct packets
//! across page boundaries (RFC 3533, sections 4 and 6). The codec
//! mapper owns the meaning of each page's granule position.

use super::{PacketReader, Source, Trim};
use crate::{Error, Result, decode_error};
use alloc::vec::Vec;

const CONTINUED: u8 = 1;
const BOS: u8 = 2;
const EOS: u8 = 4;

// An Ogg page contains a fixed header, up to 255 one-byte segment
// lengths, and at most 255 bytes per segment. Packets may span pages.
// Bound their growth separately, including large comment packets.
const MAX_PAGE: usize = 27 + 255 + 255 * 255;
const MAX_PACKET: usize = 16 * 1024 * 1024;

#[derive(Default, Debug)]
struct Page {
    flags: u8,
    serial: u32,
    number: u32,
    granule: Option<u64>,
    laces: Vec<u8>,
    body: Vec<u8>,
}

fn read(source: &mut dyn Source, offset: &mut u64, bytes: &mut [u8]) -> Result<()> {
    source.read_exact_at(*offset, bytes)?;
    *offset = offset
        .checked_add(u64::try_from(bytes.len()).map_err(|_| Error::UnexpectedEof)?)
        .ok_or(Error::UnexpectedEof)?;
    Ok(())
}

impl Page {
    fn read(&mut self, source: &mut dyn Source, offset: &mut u64) -> Result<()> {
        let mut header = [0; 27];
        read(source, offset, &mut header)?;
        if &header[..5] != b"OggS\0" || header[5] & !(BOS | EOS | CONTINUED) != 0 {
            return decode_error("ogg: invalid page header");
        }
        self.laces.resize(usize::from(header[26]), 0);
        read(source, offset, &mut self.laces)?;
        let size = self.laces.iter().map(|&n| usize::from(n)).sum();
        self.body.resize(size, 0);
        read(source, offset, &mut self.body)?;

        // The checksum field itself represents four zeros for the CRC.
        let stored = u32::from_le_bytes([header[22], header[23], header[24], header[25]]);
        header[22..26].fill(0);
        if stored != crc([&header, &self.laces, &self.body]) {
            return decode_error("ogg: invalid page checksum");
        }
        self.flags = header[5];
        self.serial = u32::from_le_bytes([header[14], header[15], header[16], header[17]]);
        self.number = u32::from_le_bytes([header[18], header[19], header[20], header[21]]);

        // A granule of -1 means no packet ends on this page. Vorbis
        // and FLAC otherwise count PCM frames per channel.
        let raw = u64::from_le_bytes(header[6..14].try_into().map_err(|_| Error::UnexpectedEof)?);
        self.granule = (raw != u64::MAX).then_some(raw);
        Ok(())
    }
}

// RFC 3533 section 6. The unreflected CRC starts at zero. Index by the
// outgoing high byte XOR the next input to reduce eight bits at once.
fn crc(parts: [&[u8]; 3]) -> u32 {
    static TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0usize;
        while i < 256 {
            // With the implicit x^32 term removed the polynomial is 0x04c11db7.
            let mut rem = u32::from_be_bytes([i.to_le_bytes()[0], 0, 0, 0]);
            let mut bit = 0;
            while bit < 8 {
                rem = (rem << 1) ^ if rem >> 31 != 0 { 0x04c1_1db7 } else { 0 };
                bit += 1;
            }
            table[i] = rem;
            i += 1;
        }
        table
    };
    let mut state = 0u32;
    for &byte in parts.into_iter().flatten() {
        let index = state.to_be_bytes()[0] ^ byte;
        state = (state << 8) ^ TABLE[usize::from(index)];
    }
    state
}

/// Cursor over one logical stream in a possibly multiplexed Ogg file.
/// Each [`PacketReader::next`] call returns a complete packet without
/// trimming. Use the page granule for codec-specific timing.
#[derive(Debug)]
pub struct Stream {
    offset: u64,
    page: Page,
    segment: usize,
    byte: usize,
}

impl Stream {
    /// Select the first stream whose identification packet is accepted.
    /// The mappings for Vorbis and FLAC each require a single, short
    /// identification packet on their beginning-of-stream page.
    ///
    /// # Errors
    /// Reports page errors, missing streams, and source failures.
    pub fn open<H>(
        source: &mut dyn Source,
        mut offset: u64,
        mut select: impl FnMut(&[u8]) -> Option<H>,
    ) -> Result<(Self, H)> {
        let mut page = Page::default();
        loop {
            page.read(source, &mut offset)?;
            if page.flags != BOS {
                return Err(Error::Unsupported("ogg: no supported audio stream"));
            }
            if matches!(&*page.laces, [0..=254])
                && let Some(header) = select(&page.body)
            {
                let byte = page.body.len();
                return Ok((
                    Self {
                        offset,
                        page,
                        segment: 1,
                        byte,
                    },
                    header,
                ));
            }
        }
    }

    /// Whether the most recent packet completed on the final page.
    #[must_use]
    pub fn is_last_page(&self) -> bool {
        self.page.flags & EOS != 0
    }

    /// Timestamp of the last complete packet on the current page.
    #[must_use]
    pub fn granule(&self) -> Option<u64> {
        self.page.granule
    }

    /// Inspect the remaining complete packets on this page without
    /// consuming them. An unfinished packet belongs to a later granule.
    pub fn remaining_packets(&self) -> impl Iterator<Item = &[u8]> {
        self.page.laces[self.segment..]
            .split_inclusive(|&n| n != 255)
            .take_while(|laces| laces.last() != Some(&255))
            .scan(&self.page.body[self.byte..], |body, laces| {
                let len = laces.iter().map(|&n| usize::from(n)).sum();
                let (packet, rest) = body.split_at_checked(len)?;
                *body = rest;
                Some(packet)
            })
    }

    /// Probe the final page for a duration estimate. Returns `None`
    /// on a sequential source or if the stream ends outside the probe.
    ///
    /// # Errors
    /// Reports a failed or truncated tail read.
    pub fn last_granule(&self, source: &mut dyn Source) -> Result<Option<u64>> {
        if self.is_last_page() {
            return Ok(self.granule());
        }
        let start = self.offset;
        let serial = self.page.serial;
        // Inspect no more than one maximum-size page at EOF. The capture
        // pattern can occur in packet contents, so require a valid checksum
        // and matching stream serial before trusting a presentation length.
        let Some(end) = source.byte_len() else {
            return Ok(None);
        };
        let offset = start.max(end.saturating_sub(MAX_PAGE as u64));
        let len = usize::try_from(end.saturating_sub(offset)).map_err(|_| Error::UnexpectedEof)?;
        let mut tail = alloc::vec![0; len];
        source.read_exact_at(offset, &mut tail)?;
        let mut page = Page::default();
        for (pos, header) in tail.windows(27).enumerate().rev() {
            if &header[..5] == b"OggS\0"
                && header[5] & EOS != 0
                && header[14..18] == serial.to_le_bytes()
                && page.read(&mut &tail[pos..], &mut 0).is_ok()
            {
                return Ok(page.granule);
            }
        }
        Ok(None)
    }

    fn next_page(&mut self, source: &mut dyn Source, partial: bool) -> Result<()> {
        // Consume the old page before overwriting its buffers. Even a
        // failed refill must leave both cursor offsets in bounds.
        self.segment = 0;
        self.byte = 0;

        // Serial and sequence numbers belong to the logical stream.
        // Other streams interleaved in the file do not advance either.
        let serial = self.page.serial;
        let expected = self.page.number.wrapping_add(1);
        loop {
            self.page.read(source, &mut self.offset)?;
            if self.page.serial == serial {
                break;
            }
        }
        if self.page.number != expected
            || self.page.flags & BOS != 0
            || (self.page.flags & CONTINUED != 0) != partial
        {
            return decode_error("ogg: discontinuous page or packet");
        }
        Ok(())
    }
}

impl PacketReader for Stream {
    fn next(&mut self, source: &mut dyn Source, packet: &mut Vec<u8>) -> Result<Option<Trim>> {
        packet.clear();
        loop {
            let Some(&lace) = self.page.laces.get(self.segment) else {
                if self.page.flags & EOS != 0 {
                    return if packet.is_empty() {
                        Ok(None)
                    } else {
                        Err(Error::UnexpectedEof)
                    };
                }
                self.next_page(source, !packet.is_empty())?;
                continue;
            };

            // A length of 255 continues the packet. A smaller segment
            // terminates it, including zero after an exact multiple of 255.
            let n = usize::from(lace);
            if packet
                .len()
                .checked_add(n)
                .is_none_or(|size| size > MAX_PACKET)
            {
                return Err(Error::LimitError("ogg: packet too large"));
            }
            let end = self.byte.checked_add(n).ok_or(Error::UnexpectedEof)?;
            let segment = self
                .page
                .body
                .get(self.byte..end)
                .ok_or(Error::UnexpectedEof)?;
            packet
                .try_reserve(n)
                .map_err(|_| Error::LimitError("ogg: packet too large"))?;
            packet.extend_from_slice(segment);
            self.segment = self.segment.saturating_add(1);
            self.byte = end;
            if lace != 255 {
                return Ok(Some(Trim::default()));
            }
        }
    }
}
