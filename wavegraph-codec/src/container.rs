//! Pull one packet at a time from a byte source. The caller owns the I/O,
//! packet storage, decoder, and display policy for optional metadata.

use crate::{AudioSpec, Error, Result};
use alloc::vec::Vec;

/// Leading and embedded ID3v2 metadata and ID3v1 footers.
pub mod id3;
/// ISO base media audio tracks.
pub mod mp4;
pub mod ogg;
pub mod xiph;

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
