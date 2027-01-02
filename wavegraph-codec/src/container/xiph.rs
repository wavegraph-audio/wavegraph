// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Metadata shared by native FLAC and Ogg Vorbis. As in Symphonia's
//! Vorbis mapper, a METADATA_BLOCK_PICTURE comment carries the same
//! binary picture block as a native FLAC file, encoded as Base64.

use super::{MAX_BYTES, Tags};
use crate::{Error, Result};
use alloc::vec::Vec;

fn word(data: &mut &[u8]) -> Result<[u8; 4]> {
    let (bytes, rest) = data.split_first_chunk().ok_or(Error::UnexpectedEof)?;
    *data = rest;
    Ok(*bytes)
}

fn take<'a>(data: &mut &'a [u8], len: u32) -> Result<&'a [u8]> {
    let n = usize::try_from(len).map_err(|_| Error::UnexpectedEof)?;
    let (field, rest) = data.split_at_checked(n).ok_or(Error::UnexpectedEof)?;
    *data = rest;
    Ok(field)
}

/// Read a Vorbis comment list, starting with the little-endian vendor length.
/// Return any trailing bytes (including the Vorbis framing bit, if present).
/// Ignore individual malformed text or art fields without losing later tags.
///
/// # Errors
/// Reports a truncated vendor, count, or length-delimited comment.
pub fn comments<'a>(mut data: &'a [u8], tags: &mut dyn Tags) -> Result<&'a [u8]> {
    // Vorbis I section 5.2 and RFC 9639 section 8.6. Even in FLAC, these
    // lengths are little-endian. Each iteration consumes at least four bytes.
    let vendor = u32::from_le_bytes(word(&mut data)?);
    take(&mut data, vendor)?;
    let count = u32::from_le_bytes(word(&mut data)?);
    for _ in 0..count {
        let len = u32::from_le_bytes(word(&mut data)?);
        let field = take(&mut data, len)?;
        let Some((key, value)) = core::str::from_utf8(field)
            .ok()
            .and_then(|s| s.split_once('='))
        else {
            continue;
        };
        if key.eq_ignore_ascii_case("METADATA_BLOCK_PICTURE") {
            if tags.wants_picture()
                && let Some(block) = base64(value)
            {
                let _ = picture(&block, tags);
            }
        } else if key.eq_ignore_ascii_case("COVERART") {
            // Older encoders stored the image itself, without the FLAC fields.
            if tags.wants_picture()
                && let Some(image) = base64(value)
                && let Some(mime) = media_type(&image)
            {
                tags.picture(0, mime, &image);
            }
        } else {
            tags.text(key, value);
        }
    }
    Ok(data)
}

/// Offer a FLAC PICTURE payload to the caller, excluding linked images.
///
/// # Errors
/// Reports truncated fields, an invalid type, or an invalid media type.
pub fn picture(mut data: &[u8], tags: &mut dyn Tags) -> Result<()> {
    // RFC 9639 section 8.8. All integers here are big-endian. Width,
    // height, color depth, and palette size describe the encoded image
    // and never determine how much memory to reserve for it.
    let kind = u8::try_from(u32::from_be_bytes(word(&mut data)?))
        .map_err(|_| Error::DecodeError("invalid picture type"))?;
    let len = u32::from_be_bytes(word(&mut data)?);
    let mime = core::str::from_utf8(take(&mut data, len)?)
        .map_err(|_| Error::DecodeError("invalid picture media type"))?;
    let description = u32::from_be_bytes(word(&mut data)?);
    take(&mut data, description)?;
    take(&mut data, 16)?;
    let len = u32::from_be_bytes(word(&mut data)?);
    let image = take(&mut data, len)?;
    if mime != "-->" && !image.is_empty() && tags.wants_picture() {
        tags.picture(kind, media_type(image).unwrap_or(mime), image);
    }
    Ok(())
}

// The media type can be empty or stale after a cover replacement.
fn media_type(image: &[u8]) -> Option<&'static str> {
    match image {
        [0x89, b'P', b'N', b'G', 13, 10, 26, 10, ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        _ => None,
    }
}

// RFC 4648 section 4. Four six-bit digits yield three octets. Like
// Symphonia, accept unpadded artwork. If present, padding must complete
// the final four-digit group.
fn base64(text: &str) -> Option<Vec<u8>> {
    let digits = text.trim_end_matches('=');
    let padding = text.len().checked_sub(digits.len())?;
    if padding > 2 || (padding != 0 && !text.len().is_multiple_of(4)) {
        return None;
    }
    let (quads, rest) = digits.as_bytes().as_chunks::<4>();
    let len = digits.len().checked_mul(3)? / 4;
    if rest.len() == 1 || len > MAX_BYTES {
        return None;
    }
    let mut out = Vec::new();
    out.try_reserve_exact(len).ok()?;
    for &[a, b, c, d] in quads {
        let a = digit(a)?;
        let b = digit(b)?;
        let c = digit(c)?;
        out.push(a << 2 | b >> 4);
        out.push(b << 4 | c >> 2);
        out.push(c << 6 | digit(d)?);
    }
    // A two- or three-digit suffix has four or two unused bits. They
    // must be zero regardless of whether the encoder wrote the padding.
    if let [a, b, suffix @ ..] = rest {
        let b = digit(*b)?;
        out.push(digit(*a)? << 2 | b >> 4);
        if let [c] = suffix {
            let c = digit(*c)?;
            if c & 3 != 0 {
                return None;
            }
            out.push(b << 4 | c >> 2);
        } else if b & 15 != 0 {
            return None;
        }
    }
    Some(out)
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Each ASCII range maps into 0..=61."
)]
fn digit(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Capture(bool);
    impl Tags for Capture {
        fn text(&mut self, name: &str, value: &str) {
            assert_eq!((name, value), ("TITLE", "A=B"));
            self.0 = true;
        }
    }

    #[test]
    fn comment_boundaries_and_framing() {
        let data = b"\0\0\0\0\x01\0\0\0\t\0\0\0TITLE=A=B\x01";
        let mut tags = Capture(false);
        assert_eq!(comments(data, &mut tags), Ok(&[1][..]));
        assert!(tags.0);
        assert_eq!(comments(&data[..20], &mut tags), Err(Error::UnexpectedEof));
        assert_eq!(
            picture(&[0, 0, 0, 3, 255, 255, 255, 255], &mut tags),
            Err(Error::UnexpectedEof)
        );
    }

    #[test]
    fn embedded_art_encoding() {
        assert_eq!(base64("Zg==").as_deref(), Some(b"f".as_slice()));
        assert_eq!(base64("Zg").as_deref(), Some(b"f".as_slice()));
        assert_eq!(base64("b2Y=").as_deref(), Some(b"of".as_slice()));
        assert_eq!(base64("b2Y").as_deref(), Some(b"of".as_slice()));
        assert_eq!(base64("Zm9v").as_deref(), Some(b"foo".as_slice()));
        for invalid in ["Zg==Zm9v", "a", "Zg=+", "Zg!=", "Zh=="] {
            assert!(base64(invalid).is_none());
        }
    }
}
