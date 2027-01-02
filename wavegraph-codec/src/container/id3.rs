// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Read ID3v1 and ID3v2.2 through ID3v2.4 fields, following Symphonia's
//! metadata reader. Skip unknown frames and unrequested pictures by offset.
//! A caller-supplied end confines embedded tags to their enclosing chunk.

use super::{Source, Tags, resize_bytes, text_buffer, utf8_lossy};
use crate::{Error, Result};
use alloc::{borrow::Cow, string::String, vec::Vec};

const MAX_TEXT: u32 = 64 * 1024;
const MAX_PICTURE: u32 = 16 * 1024 * 1024;

/// Read the 128-byte ID3v1 footer of a seekable source if it follows
/// `start`. Return the exclusive end without that tag, or `None` if the
/// length is unknown. Offer ID3V1_TITLE, ID3V1_ARTIST, and ID3V1_ALBUM
/// as fallbacks for missing modern tags.
///
/// # Errors
/// Returns an error if the source cannot supply the final 128 bytes.
pub fn id3v1(source: &mut dyn Source, start: u64, tags: &mut dyn Tags) -> Result<Option<u64>> {
    let end = source.byte_len();
    let Some(pos) = end.and_then(|n| n.checked_sub(128)).filter(|&p| p >= start) else {
        return Ok(end);
    };
    let mut tag = [0; 128];
    source.read_exact_at(pos, &mut tag)?;
    if !tag.starts_with(b"TAG") {
        return Ok(end);
    }
    // ID3v1 lays out three 30-byte, NUL-padded Latin-1 fields after TAG.
    for (key, field) in [
        ("ID3V1_TITLE", &tag[3..33]),
        ("ID3V1_ARTIST", &tag[33..63]),
        ("ID3V1_ALBUM", &tag[63..93]),
    ] {
        let text = latin1(field.split(|&b| b == 0).next().unwrap_or_default())?;
        if !text.trim().is_empty() {
            tags.text(key, text.trim());
        }
    }
    Ok(Some(pos))
}

/// Read consecutive ID3v2 tags beginning at `start`. Return the first
/// byte after the tags, or `start` when there is no ID3 marker. `end` is
/// an optional exclusive byte offset, for instance the end of a RIFF chunk.
/// Text frames over 64 KiB and pictures over 16 MiB are skipped. The
/// 16 MiB bound also applies to entire v2.2 and v2.3 tags encoded with
/// tag-wide unsynchronisation, which require unescaping before parsing.
///
/// # Errors
/// Returns an error for I/O failure, invalid tag sizes, or a tag extending
/// beyond the input. Malformed frames never move the next tag boundary.
pub fn read(
    source: &mut dyn Source,
    mut start: u64,
    end: Option<u64>,
    tags: &mut dyn Tags,
) -> Result<u64> {
    let limit = end
        .unwrap_or(u64::MAX)
        .min(source.byte_len().unwrap_or(u64::MAX));
    while limit.saturating_sub(start) >= 10 {
        let mut header = [0; 10];
        match source.read_exact_at(start, &mut header) {
            Err(Error::UnexpectedEof) => break,
            result => result?,
        }
        if !header.starts_with(b"ID3") {
            break;
        }
        // ID3v2.4 structure, section 3.1. The 28-bit size excludes the
        // ten-byte header and, when present, the ten-byte footer.
        let [_, _, _, version, _, flags, a, b, c, d] = header;
        let size = syncsafe([a, b, c, d]).ok_or(Error::DecodeError("id3: invalid size"))?;
        let pos = start.checked_add(10).ok_or(Error::UnexpectedEof)?;
        let stop = pos
            .checked_add(u64::from(size))
            .ok_or(Error::UnexpectedEof)?;
        let footer = if version == 4 && flags & 0x10 != 0 {
            10
        } else {
            0
        };
        start = stop
            .checked_add(footer)
            .filter(|&n| n <= limit)
            .ok_or(Error::UnexpectedEof)?;

        // Compressed v2.2 tags have no standardized compression scheme.
        if !(2..=4).contains(&version) || (version == 2 && flags & 0x40 != 0) {
            continue;
        }
        // In v2.2 and v2.3, frame sizes are measured *before* insertion
        // of escape bytes. Recover the logical byte stream first. In v2.4
        // each frame can instead be unescaped independently after reading.
        if version < 4 && flags & 0x80 != 0 {
            if size <= MAX_PICTURE {
                let mut data = payload(source, pos, size)?;
                unescape(&mut data);
                let length = u64::try_from(data.len()).map_err(|_| Error::UnexpectedEof)?;
                frames(&mut data.as_slice(), 0, length, version, flags, tags)?;
            }
        } else {
            frames(source, pos, stop, version, flags, tags)?;
        }
    }
    Ok(start)
}

// A syncsafe integer avoids accidental MPEG sync words by keeping each
// high bit clear. Each byte contributes seven successive bits, MSB first.
fn syncsafe([a, b, c, d]: [u8; 4]) -> Option<u32> {
    ((a | b | c | d) < 128)
        .then_some(u32::from(a) << 21 | u32::from(b) << 14 | u32::from(c) << 7 | u32::from(d))
}

fn unescape(data: &mut Vec<u8>) {
    let mut ff = false;
    data.retain(|&byte| {
        let keep = !(ff && byte == 0);
        ff = byte == 0xff;
        keep
    });
}

fn payload(source: &mut dyn Source, pos: u64, bytes: u32) -> Result<Vec<u8>> {
    let size = usize::try_from(bytes).map_err(|_| Error::LimitError("id3: field too large"))?;
    let mut data = Vec::new();
    resize_bytes(&mut data, size)?;
    source.read_exact_at(pos, &mut data)?;
    Ok(data)
}

fn frames(
    source: &mut dyn Source,
    mut pos: u64,
    end: u64,
    version: u8,
    flags: u8,
    tags: &mut dyn Tags,
) -> Result<()> {
    // Section 3.2 of ID3v2.3 excludes the size word itself. Section 3.2
    // of ID3v2.4 includes it and uses a syncsafe length.
    if flags & 0x40 != 0 && end.saturating_sub(pos) >= 4 {
        let mut bytes = [0; 4];
        source.read_exact_at(pos, &mut bytes)?;
        let skip = if version == 3 {
            u32::from_be_bytes(bytes).checked_add(4)
        } else {
            syncsafe(bytes).filter(|&len| len >= 6)
        };
        let Some(skip) = skip else { return Ok(()) };
        pos = pos
            .checked_add(u64::from(skip))
            .ok_or(Error::UnexpectedEof)?;
    }
    let len = if version == 2 { 6 } else { 10 };
    while end.saturating_sub(pos) >= len {
        let mut raw = [0; 10];
        let header = if version == 2 {
            &mut raw[..6]
        } else {
            &mut raw[..]
        };
        source.read_exact_at(pos, header)?;
        if raw[0] == 0 {
            break;
        }
        let (id, size) = if version == 2 {
            (&raw[..3], u32::from_be_bytes([0, raw[3], raw[4], raw[5]]))
        } else {
            let bytes = [raw[4], raw[5], raw[6], raw[7]];
            let size = if version == 4 {
                let Some(size) = syncsafe(bytes) else { break };
                size
            } else {
                u32::from_be_bytes(bytes)
            };
            (&raw[..4], size)
        };
        let data = pos.checked_add(len).ok_or(Error::UnexpectedEof)?;
        let Some(next) = data.checked_add(u64::from(size)).filter(|&n| n <= end) else {
            break;
        };
        pos = next;

        // Unsupported encrypted or compressed frames still have trustworthy
        // outer boundaries. The following frames may be plain text.
        let format = raw[9];
        let unsupported = if version == 4 { 0x0c } else { 0xc0 };
        if format & unsupported != 0 {
            continue;
        }
        let key = match id {
            b"TIT2" | b"TT2" => "TITLE",
            b"TPE1" | b"TP1" => "ARTIST",
            b"TALB" | b"TAL" => "ALBUM",
            b"TBPM" | b"TBP" => "BPM",
            b"TKEY" | b"TKE" => "KEY",
            b"TXXX" | b"TXX" => "TXXX",
            b"APIC" | b"PIC" if tags.wants_picture() => "APIC",
            _ => continue,
        };
        let limit = if key == "APIC" { MAX_PICTURE } else { MAX_TEXT };
        if size > limit {
            continue;
        }
        let mut bytes = payload(source, data, size)?;
        if version == 4 && (flags & 0x80 != 0 || format & 2 != 0) {
            unescape(&mut bytes);
        }
        // Skip a one-byte group ID and the v2.4 data length indicator,
        // when flagged, before reading the frame's text encoding.
        let group_mask = if version == 4 { 0x40 } else { 0x20 };
        let mut bytes = bytes.as_slice();
        if format & group_mask != 0
            && let Some((_, rest)) = bytes.split_first()
        {
            bytes = rest;
        }
        if version == 4 && format & 1 != 0 {
            let Some((_, rest)) = bytes.split_first_chunk::<4>() else {
                continue;
            };
            bytes = rest;
        }
        let Some((&encoding, body)) = bytes.split_first() else {
            continue;
        };
        if key == "APIC" {
            picture(body, encoding, version == 2, tags);
        } else {
            text(key, body, encoding, tags)?;
        }
    }
    Ok(())
}

fn latin1(bytes: &[u8]) -> Result<String> {
    let mut text = text_buffer(bytes.len())?;
    for &byte in bytes {
        text.push(char::from(byte));
    }
    Ok(text)
}

fn text(key: &str, bytes: &[u8], encoding: u8, tags: &mut dyn Tags) -> Result<()> {
    // Decode the whole frame so the description and value of a user text
    // frame share one byte order, even if the second string omits its BOM.
    let decoded = match encoding {
        0 => Cow::Owned(latin1(bytes)?),
        1 | 2 => {
            let decode = if encoding == 1 && bytes.starts_with(&[0xff, 0xfe]) {
                u16::from_le_bytes
            } else {
                u16::from_be_bytes
            };
            let words = bytes.as_chunks::<2>().0.iter().copied().map(decode);
            let mut text = text_buffer(words.len())?;
            for ch in char::decode_utf16(words) {
                text.push(ch.unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            Cow::Owned(text)
        }
        3 => utf8_lossy(bytes)?,
        _ => return Ok(()),
    };
    let mut strings = decoded
        .split('\0')
        .map(|s| s.trim_start_matches('\u{feff}').trim());
    let name = if key == "TXXX" {
        let Some(description) = strings.next() else {
            return Ok(());
        };
        description
    } else {
        key
    };
    if let Some(value) = strings.find(|s| !s.is_empty()) {
        tags.text(name, value);
    }
    Ok(())
}

fn picture(bytes: &[u8], encoding: u8, legacy: bool, tags: &mut dyn Tags) {
    // ID3v2.2 PIC uses a three-byte format instead of a MIME string.
    let (mime, rest) = if legacy {
        let Some((format, rest)) = bytes.split_first_chunk::<3>() else {
            return;
        };
        let mime = match format {
            b"PNG" => "image/png",
            b"JPG" => "image/jpeg",
            _ => return,
        };
        (mime, rest)
    } else {
        let Some((mime, rest)) = terminated(bytes, false) else {
            return;
        };
        let Ok(mime) = str::from_utf8(mime) else {
            return;
        };
        (mime, rest)
    };
    let Some((&kind, rest)) = rest.split_first() else {
        return;
    };
    let Some((_, data)) = terminated(rest, matches!(encoding, 1 | 2)) else {
        return;
    };
    if mime != "-->" && !data.is_empty() {
        tags.picture(kind, mime, data);
    }
}

// In UTF-16 only a zero code unit at an aligned offset terminates the
// description. A zero byte within a nonzero code unit is ordinary text.
fn terminated(bytes: &[u8], wide: bool) -> Option<(&[u8], &[u8])> {
    let (width, end) = if wide {
        let units = bytes.as_chunks::<2>().0;
        (
            2,
            units
                .iter()
                .position(|&unit| unit == [0, 0])?
                .checked_mul(2)?,
        )
    } else {
        (1, bytes.iter().position(|&b| b == 0)?)
    };
    Some((bytes.get(..end)?, bytes.get(end.checked_add(width)?..)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fields {
        text: Vec<(String, String)>,
        art: Vec<u8>,
    }

    impl Tags for Fields {
        fn text(&mut self, key: &str, value: &str) {
            self.text.push((key.into(), value.into()));
        }

        fn wants_picture(&self) -> bool {
            true
        }

        fn picture(&mut self, kind: u8, mime: &str, data: &[u8]) {
            assert_eq!(kind, 3);
            assert_eq!(mime, "image/png");
            self.art.extend(data);
        }
    }

    #[test]
    fn reads_consecutive_tags_with_different_encodings() -> Result<()> {
        // A v2.2 Latin-1 title, a v2.3 UTF-16LE user field with an escaped
        // BOM, and a v2.4 picture with a UTF-16BE description and footer.
        let mut tags = b"ID3\x02\0\0\0\0\0\x0bTT2\0\0\x05\0Caf\xe9\
            ID3\x03\0\x80\0\0\0\x1aTXXX\0\0\0\x0f\0\0\x01\xff\0\xfeK\0E\0Y\0\0\0A\0m\0\
            ID3\x04\0\x10\0\0\0\x1dAPIC\0\0\0\x13\0\x02\x02image/png\0\x03\0X\0\0\xff\0\xe0\
            3DI\x04\0\x10\0\0\0\x1daudio"
            .as_slice();
        let mut fields = Fields::default();
        let end = read(&mut tags, 0, None, &mut fields)?;
        assert_eq!(
            tags.get(usize::try_from(end).map_err(|_| Error::UnexpectedEof)?..),
            Some(b"audio".as_slice())
        );
        assert_eq!(
            fields.text,
            [("TITLE".into(), "Café".into()), ("KEY".into(), "Am".into())]
        );
        assert_eq!(fields.art, [0xff, 0xe0]);
        Ok(())
    }

    #[test]
    fn constrains_both_tags_and_frames_to_the_enclosing_chunk() -> Result<()> {
        let mut bytes = b"ID3\x04\0\0\0\0\0\x0aTIT2\0\0\0\x04\0\0\x03ABC".as_slice();
        let mut fields = Fields::default();
        assert_eq!(
            read(&mut bytes, 0, Some(19), &mut fields),
            Err(Error::UnexpectedEof)
        );
        assert_eq!(read(&mut bytes, 0, Some(20), &mut fields)?, 20);
        assert!(fields.text.is_empty());
        Ok(())
    }

    #[test]
    fn a_title_scan_skips_the_picture_payload() -> Result<()> {
        struct File;
        impl Source for File {
            fn byte_len(&self) -> Option<u64> {
                Some(50)
            }

            fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
                // Fail any read of the sixteen picture bytes at 20..36.
                let mut file = b"ID3\x03\0\0\0\0\0\x28\
                    APIC\0\0\0\x10\0\0\0image/jpeg\0\x03\0bk\
                    TIT2\0\0\0\x04\0\0\0Set"
                    .as_slice();
                let size = u64::try_from(buf.len()).map_err(|_| Error::UnexpectedEof)?;
                if offset < 36 && offset.saturating_add(size) > 20 {
                    return Err(Error::DecodeError("unexpected picture read"));
                }
                file.read_at(offset, buf)
            }
        }

        struct Title(String);
        impl Tags for Title {
            fn text(&mut self, key: &str, value: &str) {
                assert_eq!(key, "TITLE");
                self.0 = value.into();
            }
        }

        let mut title = Title(String::new());
        assert_eq!(read(&mut File, 0, None, &mut title)?, 50);
        assert_eq!(title.0, "Set");
        Ok(())
    }
}
