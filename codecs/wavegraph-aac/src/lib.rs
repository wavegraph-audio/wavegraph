// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// Previous Author: Kostya Shishkov <kostya.shiskov@gmail.com>
//
// This source file includes code originally written for the NihAV
// project. With the author's permission, it has been relicensed for,
// and ported to the Symphonia project.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "AAC fields use fixed bit widths. Band and window limits are checked before indexing the spectral and synthesis buffers."
)]

use core::fmt;
use wavegraph_codec::dsp::{ForwardFft, complex::Complex, mdct::DecodeError};
use wavegraph_codec::{AudioSpec, BitReader, Error, Result, decode_error, unsupported_error};

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "alloc")]
pub mod adts;

mod codebooks;
mod common;
mod cpe;
mod dsp;
mod ics;

#[allow(
    clippy::approx_constant,
    clippy::excessive_precision,
    reason = "Generated tables store correctly rounded f32 values."
)]
mod tables {
    use wavegraph_codec::dsp::complex::Complex;
    include!(concat!(env!("OUT_DIR"), "/tables.rs"));
}

use common::{GASubbandInfo, validate};

/// Read an AAC-LC stream's rate and channel count without constructing a decoder.
///
/// Parses MPEG-4 AudioSpecificConfig and GASpecificConfig as defined in
/// ISO/IEC 14496-3, sections 1.6.2 and 4.4.1.
///
/// # Errors
///
/// Rejects malformed configurations and unsupported object types or
/// frame layouts. The caller must check the rate and channel count.
pub fn audio_specific_config(data: &[u8]) -> Result<AudioSpec> {
    let mut bs = BitReader::new(data);
    if bs.read_bits_leq32(5)? != 2 {
        return unsupported_error("aac: expected AAC-LC");
    }

    // The frequency index 15 carries an explicit 24-bit rate. The two
    // reserved indices must not be used to access the lookup table.
    const RATES: [u32; 13] = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
        8_000, 7_350,
    ];
    let rate = match bs.read_bits_leq32(4)? {
        15 => bs.read_bits_leq32(24)?,
        idx @ 0..=12 => RATES[idx as usize],
        _ => return decode_error("aac: reserved frequency index"),
    };
    let channels = bs.read_bits_leq32(4)? as usize;
    if bs.read_bool()? {
        return unsupported_error("aac: 960-sample frames");
    }
    if bs.read_bool()? {
        bs.ignore_bits(14)?; // coreCoderDelay
    }
    if bs.read_bool()? && bs.read_bool()? {
        return unsupported_error("aac: extensionFlag3");
    }

    // Backward-compatible HE-AAC can declare a low-complexity core and
    // signal spectral band replication in the trailing sync extension.
    if bs.bits_left() >= 16
        && bs.read_bits_leq32(11)? == 0x2b7
        && bs.read_bits_leq32(5)? == 5
        && bs.read_bool()?
    {
        return unsupported_error("aac: spectral band replication");
    }
    Ok(AudioSpec { rate, channels })
}

/// An AAC-LC decoder that owns its transform and spectral storage.
pub struct AacFrameDecoder {
    stream: AacStreamDecoder,
    spectra: [[f32; 1024]; 2],
    pcm: [f32; 2048],
    work: [Complex<f32>; 512],
}

/// Private state of one AAC-LC stream. Sequential streams can borrow
/// the same [`AacScratch`] without copying overlap or spectral data.
pub struct AacStreamDecoder {
    spec: AudioSpec,
    pair: cpe::ChannelPair,
    stereo_element: Option<bool>,
}

/// Temporary storage for one packet. No contents survive as stream state.
/// Both spectra must coexist for stereo processing. The two channels
/// then reuse one inverse MDCT output and one complex FFT work area.
#[derive(Debug)]
pub struct AacScratch<'a> {
    /// One 1024-bin spectrum per channel.
    pub spectra: &'a mut [[f32; 1024]; 2],
    /// Unwindowed inverse MDCT, also used for short-window accumulation.
    pub pcm: &'a mut [f32; 2048],
    /// One 512-point complex FFT or eight successive 64-point FFTs.
    pub work: &'a mut [Complex<f32>; 512],
}

impl fmt::Debug for AacStreamDecoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AacStreamDecoder")
            .field("spec", &self.spec)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for AacFrameDecoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AacFrameDecoder")
            .field("spec", &self.spec())
            .finish_non_exhaustive()
    }
}

impl AacFrameDecoder {
    /// Prefer the container's MPEG-4 AudioSpecificConfig. If it is empty,
    /// use the rate and channel count from the demultiplexed ADTS stream.
    ///
    /// # Errors
    ///
    /// Rejects malformed configuration, unsupported profiles, and streams
    /// other than mono or stereo AAC-LC with 1,024 samples per channel.
    pub fn try_new(extra_data: &[u8], sample_rate: u32, channels: usize) -> Result<Self> {
        let stream = AacStreamDecoder::try_new(extra_data, sample_rate, channels)?;
        Ok(Self::new(stream))
    }

    /// Initialize from a known AAC-LC rate and channel count, including
    /// in static storage on a target with a small stack.
    ///
    /// # Errors
    ///
    /// Rejects a zero rate and channel counts other than one or two.
    pub const fn from_adts(rate: u32, channels: usize) -> Result<Self> {
        match AacStreamDecoder::from_adts(rate, channels) {
            Ok(stream) => Ok(Self::new(stream)),
            Err(error) => Err(error),
        }
    }

    const fn new(stream: AacStreamDecoder) -> Self {
        Self {
            stream,
            spectra: [[0.0; 1024]; 2],
            pcm: [0.0; 2048],
            work: [Complex::new(0.0, 0.0); 512],
        }
    }

    /// Return the sample rate and channel count of the decoded PCM.
    #[must_use]
    pub fn spec(&self) -> AudioSpec {
        self.stream.spec()
    }

    /// Return the number of samples per channel in an AAC-LC access unit.
    #[must_use]
    pub fn max_frames(&self) -> usize {
        self.stream.max_frames()
    }

    /// Reset overlap history and noise generation after a seek or discontinuity.
    pub fn reset(&mut self) {
        self.stream.reset();
    }

    /// Decode one raw access unit without ADTS headers into caller-owned PCM planes.
    ///
    /// # Errors
    ///
    /// Undersized output fails before history changes and can be retried.
    /// Malformed or unsupported elements return an error and reset history.
    pub fn decode_into(&mut self, frame: &[u8], output: &mut [&mut [f32]]) -> Result<usize> {
        self.decode(frame, output, dsp::Fft::Software)
            .map_err(DecodeError::into_codec_error)
    }

    /// Decode one raw access unit with an unnormalized, in-place forward
    /// complex FFT in natural order. Each channel uses one 512-point
    /// transform or eight 64-point transforms. The callback may borrow
    /// an accelerator for this call. The decoder owns the overlap state.
    ///
    /// # Errors
    ///
    /// As for [`Self::decode_into`]. A transform error aborts the packet
    /// and resets both channels. Discard any partial output in that case.
    pub fn decode_into_with_fft(
        &mut self,
        frame: &[u8],
        output: &mut [&mut [f32]],
        mut forward: impl FnMut(&mut [Complex<f32>]) -> Result<()>,
    ) -> Result<usize> {
        self.decode(frame, output, dsp::Fft::External(&mut forward))
            .map_err(DecodeError::into_codec_error)
    }

    /// Attach an owned or exclusively borrowed forward transform. The
    /// decoder keeps its existing stream state. No hardware is selected
    /// by enabling a Cargo feature.
    ///
    /// # Errors
    ///
    /// Rejects an engine missing either the long or short window size. The
    /// [`AttachError`] returns this decoder, so the stream can continue
    /// without losing its overlap history. The engine is dropped. Pass
    /// `&mut engine` to keep it.
    #[allow(
        clippy::result_large_err,
        reason = "Return the inline decoder by value without allocating."
    )]
    pub fn with_fft<F: ForwardFft>(
        self,
        fft: F,
    ) -> core::result::Result<AacWithFft<F>, AttachError> {
        if !fft.supports(512) || !fft.supports(64) {
            return Err(AttachError { decoder: self });
        }
        Ok(AacWithFft { decoder: self, fft })
    }

    fn decode<E>(
        &mut self,
        frame: &[u8],
        output: &mut [&mut [f32]],
        fft: dsp::Fft<'_, E>,
    ) -> core::result::Result<usize, DecodeError<E>> {
        let mut scratch = AacScratch {
            spectra: &mut self.spectra,
            pcm: &mut self.pcm,
            work: &mut self.work,
        };
        self.stream.decode(frame, output, &mut scratch, fft)
    }
}

impl AacStreamDecoder {
    /// Prefer the container's MPEG-4 AudioSpecificConfig. If it is empty,
    /// use the rate and channel count from the demultiplexed ADTS stream.
    ///
    /// # Errors
    ///
    /// Rejects malformed configuration, unsupported profiles, and streams
    /// other than mono or stereo AAC-LC with 1,024 samples per channel.
    pub fn try_new(extra_data: &[u8], sample_rate: u32, channels: usize) -> Result<Self> {
        let spec = if extra_data.is_empty() {
            AudioSpec {
                rate: sample_rate,
                channels,
            }
        } else {
            audio_specific_config(extra_data)?
        };
        Self::from_adts(spec.rate, spec.channels)
    }

    /// Initialize from a known AAC-LC rate and channel count, including
    /// in static storage on a target with a small stack.
    ///
    /// # Errors
    ///
    /// Rejects a zero rate and channel counts other than one or two.
    pub const fn from_adts(rate: u32, channels: usize) -> Result<Self> {
        if rate == 0 || channels == 0 || channels > 2 {
            return Err(Error::Unsupported("aac: expected mono or stereo AAC-LC"));
        }
        let spec = AudioSpec { rate, channels };
        Ok(Self {
            spec,
            pair: cpe::ChannelPair::new(GASubbandInfo::find(spec.rate)),
            stereo_element: None,
        })
    }

    /// Return the sample rate and channel count of the decoded PCM.
    #[must_use]
    pub fn spec(&self) -> AudioSpec {
        self.spec
    }

    /// Return the number of samples per channel in an AAC-LC access unit.
    #[must_use]
    pub fn max_frames(&self) -> usize {
        1024
    }

    /// Reset overlap history and noise generation after a seek or discontinuity.
    pub fn reset(&mut self) {
        self.pair.reset();
        self.stereo_element = None;
    }

    /// Decode one packet with the software FFT and caller-owned scratch.
    ///
    /// # Errors
    ///
    /// As for [`AacFrameDecoder::decode_into`]. A short output plane can
    /// be retried without losing history. Scratch may be dirty on entry.
    pub fn decode_with_scratch(
        &mut self,
        frame: &[u8],
        output: &mut [&mut [f32]],
        scratch: &mut AacScratch<'_>,
    ) -> Result<usize> {
        self.decode(frame, output, scratch, dsp::Fft::Software)
            .map_err(DecodeError::into_codec_error)
    }

    /// Decode one packet with borrowed scratch and a forward complex FFT.
    ///
    /// # Errors
    ///
    /// As for [`AacFrameDecoder::decode_into_with_fft`]. A failed transform
    /// clears both histories. Discard any partial output.
    pub fn decode_with_scratch_and_fft(
        &mut self,
        frame: &[u8],
        output: &mut [&mut [f32]],
        scratch: &mut AacScratch<'_>,
        mut forward: impl FnMut(&mut [Complex<f32>]) -> Result<()>,
    ) -> Result<usize> {
        self.decode(frame, output, scratch, dsp::Fft::External(&mut forward))
            .map_err(DecodeError::into_codec_error)
    }

    fn decode<E>(
        &mut self,
        frame: &[u8],
        output: &mut [&mut [f32]],
        scratch: &mut AacScratch<'_>,
        mut fft: dsp::Fft<'_, E>,
    ) -> core::result::Result<usize, DecodeError<E>> {
        let mut slots: [&mut [f32]; 2] = Default::default();
        let planes = &mut slots[..self.spec.channels];
        let mut available = output.iter_mut();
        for plane in &mut *planes {
            *plane = available
                .next()
                .and_then(|plane| plane.get_mut(..1024))
                .ok_or(Error::LimitError("aac: insufficient output space"))?;
        }
        let mut bits = BitReader::new(frame);
        if let Err(error) = self.decode_ga(&mut bits, scratch.spectra) {
            self.reset();
            return Err(error.into());
        }
        // Failure on the right can follow an updated left-channel delay.
        // Reset both before exposing either decoder to the next packet.
        if let Err(error) = self.pair.synth_audio(
            scratch,
            planes,
            GASubbandInfo::find_idx(self.spec.rate),
            &mut fft,
        ) {
            self.reset();
            return Err(error.into());
        }
        Ok(1024)
    }

    fn decode_ga(&mut self, bs: &mut BitReader<'_>, spectra: &mut [[f32; 1024]; 2]) -> Result<()> {
        let channels = self.spec.channels;
        let mut cur_ch = 0;
        let mut stereo_element = false;
        loop {
            let id = bs.read_bits_leq32(3)?;

            match id {
                0 | 3 => {
                    // ID_SCE or ID_LFE
                    let _tag = bs.read_bits_leq32(4)?;
                    validate!(cur_ch < channels && self.stereo_element != Some(true));
                    self.pair.decode_ga_sce(bs, cur_ch, &mut spectra[cur_ch])?;
                    cur_ch += 1;
                }
                1 => {
                    // ID_CPE
                    let _tag = bs.read_bits_leq32(4)?;
                    validate!(cur_ch == 0 && channels == 2 && self.stereo_element != Some(false));
                    stereo_element = true;
                    self.pair.decode_ga_cpe(bs, spectra)?;
                    cur_ch += 2;
                }
                2 => {
                    // ID_CCE
                    return unsupported_error("aac: coupling channel element");
                }
                4 => {
                    // ID_DSE
                    let _id = bs.read_bits_leq32(4)?;
                    let align = bs.read_bool()?;
                    let mut count = bs.read_bits_leq32(8)?;
                    if count == 255 {
                        count += bs.read_bits_leq32(8)?;
                    }
                    if align {
                        bs.realign();
                    }
                    bs.ignore_bits(count * 8)?;
                }
                5 => {
                    // ID_PCE
                    return unsupported_error("aac: program config");
                }
                6 => {
                    // ID_FIL
                    let mut count = bs.read_bits_leq32(4)?;
                    if count == 15 {
                        count += bs.read_bits_leq32(8)?;
                        count -= 1;
                    }

                    // Fill extensions do not change AAC-LC core output.
                    bs.ignore_bits(count * 8)?;
                }
                7 => {
                    // ID_TERM
                    break;
                }
                _ => unreachable!(),
            };
        }
        validate!(cur_ch == channels);
        self.stereo_element = Some(stereo_element);
        Ok(())
    }
}

const MISSING_LENGTHS: Error = Error::Unsupported("aac: need 512- and 64-point forward FFTs");

/// A transform rejected by [`AacFrameDecoder::with_fft`]. It holds the
/// decoder, unchanged. Converting into [`Error`] drops the decoder.
pub struct AttachError {
    decoder: AacFrameDecoder,
}

impl AttachError {
    /// Recover the decoder and its stream state.
    #[must_use]
    pub fn into_decoder(self) -> AacFrameDecoder {
        self.decoder
    }
}

impl fmt::Debug for AttachError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AttachError").finish_non_exhaustive()
    }
}

impl fmt::Display for AttachError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        MISSING_LENGTHS.fmt(f)
    }
}

impl core::error::Error for AttachError {}

impl From<AttachError> for Error {
    fn from(_: AttachError) -> Self {
        MISSING_LENGTHS
    }
}

/// A decoder paired with an explicit execution resource. Only the resource
/// is additional storage. Both channels still reuse the decoder's scratch.
#[derive(Debug)]
pub struct AacWithFft<F> {
    decoder: AacFrameDecoder,
    fft: F,
}

impl<F: ForwardFft> AacWithFft<F> {
    /// Return the sample rate and channel count of the decoded PCM.
    #[must_use]
    pub fn spec(&self) -> AudioSpec {
        self.decoder.spec()
    }

    /// Return the number of samples per channel in one access unit.
    #[must_use]
    pub fn max_frames(&self) -> usize {
        self.decoder.max_frames()
    }

    /// Clear stream history while retaining the selected transform.
    pub fn reset(&mut self) {
        self.decoder.reset();
    }

    /// Decode an access unit with the configured forward FFT.
    ///
    /// # Errors
    ///
    /// Returns packet errors as in [`AacFrameDecoder::decode_into`]. A
    /// transform failure preserves its cause and resets both channels.
    /// Discard the partial output and recover the engine before retrying.
    pub fn decode_into(
        &mut self,
        frame: &[u8],
        output: &mut [&mut [f32]],
    ) -> core::result::Result<usize, DecodeError<F::Error>> {
        self.decoder.decode(
            frame,
            output,
            dsp::Fft::External(&mut |block| self.fft.forward(block)),
        )
    }

    /// Release the resource without discarding the current overlap history.
    pub fn into_parts(self) -> (AacFrameDecoder, F) {
        (self.decoder, self.fft)
    }
}
