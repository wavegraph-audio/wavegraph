// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Decode complete MPEG Layer III frames into caller-owned, planar PCM.
//!
//! Keep one [`Mp3FrameDecoder`] per stream. Lend each decoder the same
//! scratch space in turn. The decoder retains only the format, compressed
//! reservoir, hybrid overlap, and polyphase history between calls.
//!
//! The caller supplies a frame at a known boundary and handles file tags,
//! timing, gapless trimming, and seeking. A seek needs enough preceding
//! packets to restore the bit reservoir and both synthesis filters.
//!
//! Derived from the [WaveGraph fork of Symphonia](https://github.com/wavegraph-audio/symphonia).

#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "alloc")]
pub mod container;

mod common;
mod layer3;
mod synthesis;

use common::FrameHeader;
use core::fmt;
use wavegraph_codec::{AudioSpec, Error, Result, decode_error};

/// Stream format and buffer sizes obtained from a single four-byte header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mp3FrameInfo {
    /// Native sample rate and channel count.
    pub spec: AudioSpec,
    /// Untrimmed PCM samples per channel.
    pub frames: usize,
    /// Total packet length in bytes, including the header and any CRC.
    pub frame_len: usize,
}

impl Mp3FrameInfo {
    /// Largest supported frame, including the optional padding byte.
    /// Both 320 kbit/s at 32 kHz and 160 kbit/s at 8 kHz reach this bound.
    pub const MAX_FRAME_LEN: usize = 1441;

    /// Parse the header at a known packet boundary.
    ///
    /// # Errors
    ///
    /// Rejects missing sync, other MPEG layers, reserved rate or version
    /// fields, and free-format streams without a header-derived length.
    pub fn parse(bytes: [u8; 4]) -> Result<Self> {
        Ok(FrameHeader::parse(bytes)?.info)
    }
}

/// Evaluate the unnormalized DCT-IV for a long subband with one complex FFT.
#[cfg(feature = "fft-dct")]
pub fn fft_dct4(x: &[f32; 18], y: &mut [f32; 18]) {
    use wavegraph_fft::dct::Dct4ViaFft;

    // For bin k, both kernels sum x[j] * cos(pi (j+1/2)(k+1/2) / 18).
    // Pairing x[2j] with x[17-2j] packs all 18 inputs into nine
    // complex samples. The plan supplies the rotations and returns
    // the bins in natural order, with no gain correction before windowing.
    Dct4ViaFft::F32_18.process_dct4_immutable(x, y);
}

/// Persistent state for one Layer III stream, independent of packet buffers.
pub struct Mp3FrameDecoder {
    spec: Option<AudioSpec>,
    layer: layer3::Layer3,
}

impl fmt::Debug for Mp3FrameDecoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mp3FrameDecoder")
            .field("spec", &self.spec)
            .finish_non_exhaustive()
    }
}

impl Default for Mp3FrameDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Mp3FrameDecoder {
    /// Scratch space in floats for two granules of two 576-line spectra.
    pub const SCRATCH_LEN: usize = layer3::SCRATCH_LEN;

    /// Scratch floats for spectral decoding and joining compressed
    /// history without borrowing the first granule of a PCM output.
    pub const PRIME_SCRATCH_LEN: usize = Self::SCRATCH_LEN + 576;

    /// Create a decoder with empty histories and no established signal format.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            spec: None,
            layer: layer3::Layer3::new(),
        }
    }

    /// The first successfully decoded or primed packet establishes the format.
    #[must_use]
    pub const fn spec(&self) -> Option<AudioSpec> {
        self.spec
    }

    /// Start a different recording on the same decoder. Discard the
    /// previous format as well as its reservoir and synthesis history.
    pub fn reset_stream(&mut self) {
        self.reset();
        self.spec = None;
    }

    /// Clear compressed and synthesis history after a seek. The format is retained.
    pub fn reset(&mut self) {
        self.layer.reset();
    }

    /// Rebuild the bit reservoir from a complete packet after [`Self::reset`].
    ///
    /// Use this only for discarded seek preroll. The decoder validates and
    /// consumes the compressed data without running either synthesis filter.
    /// Supply at least [`Self::PRIME_SCRATCH_LEN`] floats of temporary space.
    ///
    /// Before exposing PCM, fully decode enough packets with complete
    /// reservoir data to restore both filters. Layer III hybrid synthesis
    /// uses the preceding granule's overlap. Its 18 new time slots per
    /// granule then replace the 16 slots of polyphase history. Allow two
    /// granules in all (one MPEG-1 packet or two MPEG-2/2.5 packets).
    ///
    /// # Errors
    ///
    /// Returns [`Error::LimitError`] without changing state if scratch is
    /// too short. Reset the decoder after a malformed packet.
    pub fn prime_with_scratch(&mut self, frame: &[u8], scratch: &mut [f32]) -> Result<()> {
        let (header, payload) = self.packet(frame)?;
        let (spectra, work) = scratch
            .split_first_chunk_mut::<{ Self::SCRATCH_LEN }>()
            .filter(|(_, work)| work.len() >= 576)
            .ok_or(Error::LimitError("mp3: insufficient priming scratch space"))?;
        self.layer
            .with_scratch(spectra)
            .prime(payload, &header, work)?;
        self.spec = Some(header.info.spec);
        Ok(())
    }

    fn packet<'a>(&self, frame: &'a [u8]) -> Result<(FrameHeader, &'a [u8])> {
        let (bytes, body) = frame.split_first_chunk::<4>().ok_or(Error::UnexpectedEof)?;
        let header = FrameHeader::parse(*bytes)?;
        if header.info.frame_len != frame.len() {
            return decode_error("mp3: incorrect packet length");
        }
        if self.spec.is_some_and(|prior| prior != header.info.spec) {
            return decode_error("mp3: signal format changed");
        }
        // The optional protection word immediately precedes side information.
        // As in Symphonia, consume its two bytes without validating the checksum.
        let payload = body
            .get(if header.has_crc { 2.. } else { 0.. })
            .ok_or(Error::UnexpectedEof)?;
        Ok((header, payload))
    }

    /// Decode exactly one frame. Returns the untrimmed number of PCM samples
    /// written to each channel. Extra output planes and unused tails are untouched.
    ///
    /// # Errors
    ///
    /// Returns [`Error::LimitError`] for insufficient scratch or output capacity.
    /// These errors preserve all state and buffers for a retry. Discard the
    /// output on invalid packets and reset after discontinuities.
    ///
    /// # Example
    ///
    /// Lend the unused end of a large PCM plane to the decoder.
    ///
    /// ```
    /// use wavegraph_mp3::Mp3FrameDecoder;
    /// use wavegraph_codec::Result;
    ///
    /// fn decode(decoder: &mut Mp3FrameDecoder, frame: &[u8],
    ///           planes: &mut [[f32; 4608]; 2]) -> Result<usize> {
    ///     let [left, right] = planes;
    ///     let (left, scratch) = left.split_at_mut(1152);
    ///     decoder.decode_with_scratch(frame, &mut [left, right], scratch)
    /// }
    /// ```
    pub fn decode_with_scratch(
        &mut self,
        frame: &[u8],
        output: &mut [&mut [f32]],
        scratch: &mut [f32],
    ) -> Result<usize> {
        self.decode_with_dct4(frame, output, scratch, wavegraph_fft::dct::fixed::dct4_18)
    }

    /// Decode with an explicit unnormalized 18-point DCT-IV for long
    /// subbands. The fixed arrays establish the complete kernel shape.
    /// The `fft-dct` feature provides `fft_dct4` for this argument.
    /// Short windows and the synthesis filter keep their fixed kernels.
    ///
    /// # Errors
    ///
    /// The same packet and buffer checks as [`Self::decode_with_scratch`]
    /// apply before the first transform.
    pub fn decode_with_dct4(
        &mut self,
        frame: &[u8],
        output: &mut [&mut [f32]],
        scratch: &mut [f32],
        dct4: impl FnMut(&[f32; 18], &mut [f32; 18]),
    ) -> Result<usize> {
        let (header, payload) = self.packet(frame)?;
        let Mp3FrameInfo { spec, frames, .. } = header.info;

        // Reserve both buffers before the bit reservoir or filter state can change.
        let scratch =
            scratch
                .first_chunk_mut::<{ Self::SCRATCH_LEN }>()
                .ok_or(Error::LimitError(
                    "mp3: insufficient spectral scratch space",
                ))?;
        let planes = output
            .get_mut(..spec.channels)
            .filter(|planes| planes.iter().all(|p| p.len() >= frames))
            .ok_or(Error::LimitError("mp3: insufficient output space"))?;

        self.layer
            .with_scratch(scratch)
            .decode(payload, &header, planes, dct4)?;
        self.spec = Some(spec);
        Ok(frames)
    }
}
