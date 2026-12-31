//! Vorbis I packet decoding for mono and stereo streams.
//!
//! Supply the identification and setup packets once, then pass complete audio
//! packets in order. The first packet primes the overlap history and emits
//! no PCM. The caller handles Ogg granule positions and end trimming.
//! The default build borrows all storage. The optional `alloc` constructor
//! owns the same buffers and performs no allocation while decoding.
#![no_std]
#![forbid(unsafe_code)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Vorbis bit fields, bounded block indices, and floating point reconstruction."
)]

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "alloc")]
pub mod ogg;

mod common;
mod compact;
mod dsp;
mod floor;
mod frame;
mod headers;
mod residue;
mod window;

pub use compact::VorbisBook;
pub use frame::{
    VorbisBufferSizes, VorbisFrameDecoder, VorbisScratch, VorbisSetupStorage, VorbisStreamDecoder,
    VorbisWorkspace,
};

use wavegraph_codec::{Error, Result};

// Reserve before initializing any decoder buffer. Keep the Vec so that
// converting it to a boxed slice cannot trigger a second allocation.
#[cfg(feature = "alloc")]
fn try_buffer<T>(len: usize) -> Result<alloc::vec::Vec<T>> {
    let mut buffer = alloc::vec::Vec::new();
    buffer
        .try_reserve_exact(len)
        .map_err(|_| Error::LimitError("vorbis: buffer allocation failed"))?;
    Ok(buffer)
}

#[cfg(feature = "alloc")]
fn try_filled<T: Copy>(len: usize, value: T) -> Result<alloc::vec::Vec<T>> {
    let mut buffer = try_buffer(len)?;
    buffer.resize(len, value);
    Ok(buffer)
}

#[cfg(all(test, feature = "alloc"))]
#[test]
fn failed_reservation_is_a_limit_error() {
    // Capacity overflow exercises the error path without exhausting memory.
    assert!(matches!(
        try_filled(usize::MAX, [0_u16; 2]),
        Err(Error::LimitError(_))
    ));
}

// Vorbis I, section 2.1. The low bit of each byte comes first, and the
// earliest bit in each field is its least significant bit.
struct BitReaderRtl<'a> {
    data: &'a [u8],
    offset: u32,
}

impl<'a> BitReaderRtl<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }

    fn bits_left(&self) -> u64 {
        self.data.len() as u64 * 8 - u64::from(self.offset)
    }

    fn ignore_bits(&mut self, n: u32) -> Result<()> {
        if u64::from(n) > self.bits_left() {
            return Err(Error::UnexpectedEof);
        }
        let total = u64::from(self.offset) + u64::from(n);
        self.data = &self.data[(total / 8) as usize..];
        self.offset = (total % 8) as u32;
        Ok(())
    }

    #[inline]
    fn read_bit(&mut self) -> Result<u32> {
        let bit = self.data.first().ok_or(Error::UnexpectedEof)? >> self.offset;
        self.offset += 1;
        if self.offset == 8 {
            self.offset = 0;
            self.data = &self.data[1..];
        }
        Ok(u32::from(bit & 1))
    }

    fn read_bool(&mut self) -> Result<bool> {
        Ok(self.read_bit()? != 0)
    }

    fn read_bits_leq32(&mut self, n: u32) -> Result<u32> {
        if n > 32 {
            return Err(Error::LimitError("vorbis: oversized field"));
        }
        // Even an unaligned 32-bit field spans at most five bytes.
        let word = if let Some(bytes) = self.data.first_chunk::<8>() {
            u64::from_le_bytes(*bytes)
        } else {
            let mut tail = [0; 8];
            tail[..self.data.len()].copy_from_slice(self.data);
            u64::from_le_bytes(tail)
        };
        let value = (word >> self.offset) & ((1_u64 << n) - 1);
        self.ignore_bits(n)?;
        Ok(value as u32)
    }

    fn read_bits_leq64(&mut self, n: u32) -> Result<u64> {
        let low = u64::from(self.read_bits_leq32(n.min(32))?);
        if n <= 32 {
            return Ok(low);
        }
        Ok(low | (u64::from(self.read_bits_leq32(n - 32)?) << 32))
    }
}
