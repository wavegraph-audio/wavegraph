//! Pull one packet at a time from a byte source. The caller owns the I/O,
//! packet storage, decoder, and display policy for optional metadata.

use crate::{AudioSpec, Error, Result};
use alloc::{borrow::Cow, string::String, vec::Vec};

/// Leading and embedded ID3v2 metadata and ID3v1 footers.
pub mod id3;
/// ISO base media audio tracks.
pub mod mp4;
pub mod ogg;
pub mod xiph;

// A complete wire packet or field fits the Ogg packet limit. Native
// readers impose their tighter format limits before reaching this point.
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_TEXT: usize = 64 * 1024;
const ALLOCATION: Error = Error::LimitError("container: buffer allocation failed");

/// Reserve space to append one part of a packet without exceeding `limit`
/// bytes in total. Choose the limit from the format before reading any
/// parts. The caller can reuse a larger allocation across packets.
///
/// # Errors
/// Returns a limit error on length overflow, an oversized packet, or a
/// failed reservation. Existing bytes are preserved.
pub fn reserve_bytes(buf: &mut Vec<u8>, additional: usize, limit: usize) -> Result<()> {
    let end = buf
        .len()
        .checked_add(additional)
        .filter(|&len| len <= limit)
        .ok_or(Error::LimitError("container: packet too large"))?;
    if end > buf.capacity() {
        // Exact growth on every 255-byte Ogg segment could repeatedly
        // copy the entire packet. Double up to the format limit instead.
        let target = end.max(buf.capacity().saturating_mul(2).min(limit));
        buf.try_reserve_exact(target.saturating_sub(buf.len()))
            .map_err(|_| ALLOCATION)?;
    }
    Ok(())
}

/// Resize a reusable packet or metadata buffer, zeroing any new bytes.
/// Check the format's own size and source boundaries before calling.
///
/// # Errors
/// Returns a limit error without changing the buffer if the length exceeds
/// 16 MiB or the reservation fails.
pub fn resize_bytes(buf: &mut Vec<u8>, len: usize) -> Result<()> {
    if len > MAX_BYTES {
        return Err(Error::LimitError("container: field exceeds 16 MiB"));
    }
    // Vec reserves relative to length, even if a previous packet left
    // spare capacity. A shorter packet needs no new storage.
    buf.try_reserve_exact(len.saturating_sub(buf.len()))
        .map_err(|_| ALLOCATION)?;
    buf.resize(len, 0);
    Ok(())
}

/// Keep a private copy of a codec header after its input buffer is reused.
///
/// # Errors
/// Returns a limit error if the header exceeds 16 MiB or allocation fails.
pub fn copy_bytes(data: &[u8]) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reserve_bytes(&mut bytes, data.len(), MAX_BYTES)?;
    bytes.extend_from_slice(data);
    Ok(bytes)
}

// One Latin-1 byte needs at most two UTF-8 bytes. One UTF-16 code unit
// or malformed UTF-8 byte needs at most three, including U+FFFD. A
// surrogate pair yields at most four bytes for its two units.
fn text_buffer(units: usize) -> Result<String> {
    let mut text = String::new();
    text.try_reserve_exact(units.checked_mul(3).ok_or(ALLOCATION)?)
        .map_err(|_| ALLOCATION)?;
    Ok(text)
}

/// Borrow valid UTF-8 display text and replace malformed sequences with U+FFFD.
///
/// # Errors
/// Returns a limit error if the encoded field exceeds 64 KiB or allocation fails.
pub fn utf8_lossy(bytes: &[u8]) -> Result<Cow<'_, str>> {
    if bytes.len() > MAX_TEXT {
        return Err(Error::LimitError("container: text exceeds 64 KiB"));
    }
    if let Ok(text) = str::from_utf8(bytes) {
        return Ok(Cow::Borrowed(text));
    }
    let mut text = text_buffer(bytes.len())?;
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        if !chunk.invalid().is_empty() {
            text.push(char::REPLACEMENT_CHARACTER);
        }
    }
    Ok(Cow::Owned(text))
}

/// Read bytes by absolute offset, with short reads allowed. A byte slice
/// implements this trait directly. Forward-only sources can reject seeks,
/// but some readers need lookahead, footer access, or a known file length.
pub trait Source {
    /// File length in bytes if known.
    fn byte_len(&self) -> Option<u64>;

    /// Read up to `buf.len()` bytes, returning zero at EOF.
    ///
    /// # Errors
    /// Returns an error on I/O failure or an unavailable offset.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize>;

    /// Read a complete field, including across short reads.
    ///
    /// # Errors
    /// Returns an error on I/O failure, offset overflow, or truncated input.
    fn read_exact_at(&mut self, mut offset: u64, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            let n = self.read_at(offset, buf)?;
            if n == 0 {
                return Err(Error::UnexpectedEof);
            }
            buf = buf
                .get_mut(n..)
                .ok_or(Error::DecodeError("invalid read size"))?;
            offset = offset
                .checked_add(u64::try_from(n).map_err(|_| Error::UnexpectedEof)?)
                .ok_or(Error::UnexpectedEof)?;
        }
        Ok(())
    }
}

/// Display metadata sink. Text keys are native tag names or TITLE, ARTIST,
/// ALBUM, BPM, and KEY. Picture kinds follow ID3 APIC (3 front, 4 back, 0 unspecified).
pub trait Tags {
    /// Offer one text field.
    fn text(&mut self, name: &str, value: &str);
    /// Whether another picture might be useful.
    fn wants_picture(&self) -> bool {
        false
    }
    /// Offer embedded artwork.
    fn picture(&mut self, _kind: u8, _mime: &str, _data: &[u8]) {}
}

/// Header values and a cursor positioned at the first audio packet.
#[derive(Debug)]
pub struct Track<R> {
    /// State for reading successive packets.
    pub reader: R,
    /// Native sample rate and channel count.
    pub spec: AudioSpec,
    /// Estimated playable frame count at the native rate, if known.
    pub frames: Option<u64>,
    /// Decoder initialization bytes.
    pub extra: Vec<u8>,
}

/// Frames to discard after decoding a packet, in native sample frames.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Trim {
    /// Priming frames.
    pub start: u64,
    /// Padding frames.
    pub end: u64,
}

/// A cursor for exactly one selected audio stream.
pub trait PacketReader: Send {
    /// Replace `packet` with one encoded packet. Return `None` at end of stream.
    ///
    /// # Errors
    /// Returns errors for invalid packets, truncation, and I/O failures.
    fn next(&mut self, source: &mut dyn Source, packet: &mut Vec<u8>) -> Result<Option<Trim>>;
}

impl Source for &[u8] {
    fn byte_len(&self) -> Option<u64> {
        u64::try_from(self.len()).ok()
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let Ok(start) = usize::try_from(offset) else {
            return Ok(0);
        };
        let Some(bytes) = self.get(start..) else {
            return Ok(0);
        };
        let n = bytes.len().min(buf.len());
        buf[..n].copy_from_slice(&bytes[..n]);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_apply_even_when_reusing_larger_buffers() -> Result<()> {
        let mut packet = copy_bytes(b"previous packet")?;
        let capacity = packet.capacity();
        resize_bytes(&mut packet, 2)?;
        reserve_bytes(&mut packet, 2, 4)?;
        packet.extend_from_slice(b"ef");
        assert_eq!(&packet, b"pref");
        assert!(matches!(
            reserve_bytes(&mut packet, 1, 4),
            Err(Error::LimitError(_))
        ));
        assert!(matches!(
            resize_bytes(&mut packet, MAX_BYTES + 1),
            Err(Error::LimitError(_))
        ));
        assert!(matches!(
            reserve_bytes(&mut packet, usize::MAX, usize::MAX),
            Err(Error::LimitError(_))
        ));
        assert_eq!(packet.capacity(), capacity);
        assert_eq!(&packet, b"pref");
        resize_bytes(&mut packet, 6)?;
        assert_eq!(&packet, b"pref\0\0");
        Ok(())
    }

    #[test]
    fn reservation_failure_is_reported_before_writing() {
        // Capacity overflow exercises try_reserve_exact without a large allocation.
        let mut packet = Vec::new();
        assert_eq!(
            reserve_bytes(&mut packet, usize::MAX, usize::MAX),
            Err(ALLOCATION)
        );
        assert_eq!(packet.capacity(), 0);
    }

    #[test]
    fn text_limits_apply_before_utf8_replacement() -> Result<()> {
        assert!(matches!(utf8_lossy(b"title")?, Cow::Borrowed("title")));
        for bytes in [b"one\xfftwo".as_slice(), b"\xf0\x90", b"\xe0\x80\x80"] {
            assert_eq!(utf8_lossy(bytes)?, String::from_utf8_lossy(bytes));
        }
        let mut bytes = alloc::vec![0xff; MAX_TEXT];
        assert_eq!(utf8_lossy(&bytes)?.len(), 3 * MAX_TEXT);
        bytes.push(0xff);
        assert!(matches!(utf8_lossy(&bytes), Err(Error::LimitError(_))));
        Ok(())
    }
}
