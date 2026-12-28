//! Packet decoding and optional container readers shared by the WaveGraph codecs.
//!
//! Callers own the compressed bytes, PCM planes, and stream timing. A decoder
//! returns a count of frames per channel. Enable `alloc` to split a byte
//! source into packets, read tags, and obtain native frame trim counts.
//! The caller applies those trims before sample rate conversion.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "alloc")]
pub mod container;

mod pcm;
pub use pcm::PcmFormat;

mod bits;
pub use bits::BitReader;

#[cfg(feature = "dsp")]
/// Transform kernels for AAC and Vorbis.
pub mod dsp {
    pub mod mdct;
    pub use wavegraph_fft::{ForwardFft, ForwardPlans, TransformError, num_complex as complex};
}

#[cfg(feature = "mpeg")]
mod huffman;
#[cfg(feature = "mpeg")]
pub use huffman::{HuffmanCodebook, HuffmanTree};

/// Reconstruct quantized magnitudes shared by AAC and MPEG Layer III.
#[cfg(feature = "mpeg")]
pub static POW43: [f32; 8207] = include!(concat!(env!("OUT_DIR"), "/pow43.rs"));

/// Format of the samples returned by a frame decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioSpec {
    /// Frames per second.
    pub rate: u32,
    /// Number of sample planes.
    pub channels: usize,
}

/// Failure to read or reconstruct a packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// A malformed or inconsistent bitstream.
    DecodeError(&'static str),
    /// A valid profile or coding tool outside this decoder's scope.
    Unsupported(&'static str),
    /// The requested size exceeds a buffer or implementation bound.
    LimitError(&'static str),
    /// The packet ended before the requested field.
    UnexpectedEof,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::DecodeError(s) | Self::Unsupported(s) | Self::LimitError(s) => s,
            Self::UnexpectedEof => "truncated audio packet",
        })
    }
}

impl core::error::Error for Error {}

/// Result of a packet operation.
pub type Result<T> = core::result::Result<T, Error>;

/// # Errors
/// Always returns a malformed bitstream error.
#[inline]
pub fn decode_error<T>(reason: &'static str) -> Result<T> {
    Err(Error::DecodeError(reason))
}

/// # Errors
/// Always returns an unsupported format error.
#[inline]
pub fn unsupported_error<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Quantize a decoded sample to signed PCM16 without dithering.
/// Floating-point samples use unit full scale. Integers are left-aligned.
pub trait IntoPcm16 {
    /// Return the signed sample, saturating at either end of the PCM16 range.
    fn into_pcm16(self) -> i16;
}

impl IntoPcm16 for i32 {
    fn into_pcm16(self) -> i16 {
        let [high, low, _, _] = self.to_be_bytes();
        i16::from_be_bytes([high, low])
    }
}

impl IntoPcm16 for f32 {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "PCM16 truncates toward zero."
    )]
    fn into_pcm16(self) -> i16 {
        // A signed word has 15 magnitude bits. Scaling by 2^15 maps -1
        // exactly to MIN. Rust saturates +1 at MAX and maps NaN to silence.
        (self * 32_768.0) as i16
    }
}
