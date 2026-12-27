//! Packet-level audio decoding shared by the WaveGraph codecs.
//!
//! Callers own the compressed bytes, PCM planes, and stream timing. A decoder
//! returns a count of frames per channel. Container parsing, seeking, gapless
//! trimming, and sample rate conversion belong to the caller.
#![no_std]
#![forbid(unsafe_code)]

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
