// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::common::ilog;
use super::compact::{CompactBooks, VorbisBook};
use super::dsp::{DspChannel, synth};
use super::floor::{Floor, Floor0, Floor1};
use super::headers::{
    IdentHeader, Mode, read_ident_header, read_mode, read_time_domain_transforms,
};
use super::residue::ResidueSetup;
use super::window::fill_window;
use crate::BitReaderRtl;
use wavegraph_codec::dsp::mdct::{
    DecodeError, fill_fft_roots, fill_imdct_rotations, imdct_with_scratch, try_imdct_with_fft,
};
use wavegraph_codec::dsp::{ForwardFft, TransformError, complex::Complex};
use wavegraph_codec::{Error, Result, decode_error, unsupported_error};

enum FloorConfig {
    Zero(Floor0),
    One(Floor1),
}

impl FloorConfig {
    fn floor<'a>(&mut self) -> &mut dyn Floor<CompactBooks<'a>> {
        match self {
            Self::Zero(f) => f,
            Self::One(f) => f,
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Submap {
    // Both setup indices are eight-bit fields in mapping type 0.
    floor: u8,
    residue: u8,
}

struct StereoMapping {
    // With two channels, one bit identifies the magnitude channel for each coupling step.
    coupling: [u8; 32],
    steps: usize,
    mux: [u8; 2],
    num_submaps: usize,
    submaps: [Submap; 16],
}

impl StereoMapping {
    // The mono/stereo limit makes every submap's channels contiguous.
    // Keep stream order without building a 256-channel selection mask.
    fn channels(&self, submap: usize, count: usize) -> core::ops::Range<usize> {
        let left = usize::from(self.mux[0]) == submap;
        let right = count == 2 && usize::from(self.mux[1]) == submap;
        match (left, right) {
            (true, true) => 0..2,
            (true, false) => 0..1,
            (false, true) => 1..2,
            (false, false) => 0..0,
        }
    }

    fn parse(
        bs: &mut BitReaderRtl<'_>,
        channels: usize,
        floors: usize,
        residues: usize,
    ) -> Result<Self> {
        if bs.read_bits_leq32(16)? != 0 {
            return decode_error("vorbis: invalid mapping type");
        }
        let num_submaps = if bs.read_bool()? {
            bs.read_bits_leq32(4)? as usize + 1
        } else {
            1
        };
        let steps = if bs.read_bool()? {
            bs.read_bits_leq32(8)? as usize + 1
        } else {
            0
        };
        if channels == 1 && steps != 0 {
            return decode_error("vorbis: channel coupling in a mono stream");
        }
        let mut coupling = [0; 32];
        for i in 0..steps {
            let magnitude = bs.read_bit()? as u8;
            if magnitude == bs.read_bit()? as u8 {
                return decode_error("vorbis: invalid stereo coupling");
            }
            coupling[i / 8] |= magnitude << (i & 7);
        }
        if bs.read_bits_leq32(2)? != 0 {
            return decode_error("vorbis: reserved mapping flags");
        }
        let mut mux = [0; 2];
        if num_submaps > 1 {
            for m in &mut mux[..channels] {
                *m = bs.read_bits_leq32(4)? as u8;
                if usize::from(*m) >= num_submaps {
                    return decode_error("vorbis: invalid submap");
                }
            }
        }
        let mut submaps = [Submap::default(); 16];
        for map in &mut submaps[..num_submaps] {
            bs.ignore_bits(8)?;
            map.floor = bs.read_bits_leq32(8)? as u8;
            map.residue = bs.read_bits_leq32(8)? as u8;
            if usize::from(map.floor) >= floors || usize::from(map.residue) >= residues {
                return decode_error("vorbis: invalid submap indices");
            }
        }
        Ok(Self {
            coupling,
            steps,
            mux,
            num_submaps,
            submaps,
        })
    }
}

/// Storage for up to C floors, residues, and mappings each. Libvorbis commonly uses two of each.
/// Increase C when a setup header needs more, up to the format maximum of 64.
pub struct VorbisSetupStorage<const C: usize> {
    floors: [Option<FloorConfig>; C],
    residues: [Option<ResidueSetup>; C],
    mappings: [Option<StereoMapping>; C],
}

impl<const C: usize> VorbisSetupStorage<C> {
    /// Empty storage suitable for static initialization.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            floors: [const { None }; C],
            residues: [const { None }; C],
            mappings: [const { None }; C],
        }
    }
}

impl<const C: usize> Default for VorbisSetupStorage<C> {
    fn default() -> Self {
        Self::new()
    }
}

/// Buffers supplied by the application for setup and packet decoding.
pub struct VorbisWorkspace<'w, const C: usize> {
    /// Parsed floor, residue, mapping, and mode structures.
    pub setup: &'w mut VorbisSetupStorage<C>,
    /// One descriptor per codebook. The setup packet's eighth byte, plus one, is the count.
    pub books: &'w mut [VorbisBook],
    /// Shared prefix-tree nodes. A codebook with N used entries needs max(1, N - 1) nodes.
    pub nodes: &'w mut [[u16; 2]],
    /// Window, spectral, overlap, and residue storage in floats.
    pub samples: &'w mut [f32],
    /// Precomputed roots, rotations, and transform scratch.
    pub transform: &'w mut [Complex<f32>],
    /// Residue classifications.
    pub partitions: &'w mut [u8],
}

/// Buffer lengths derived from the Vorbis identification packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VorbisBufferSizes {
    /// Number of f32 values for the decoder.
    pub samples: usize,
    /// Number of complex values for the decoder.
    pub transform: usize,
    /// Worst-case number of residue classifications.
    pub partitions: usize,
    /// Maximum number of output samples per plane in one packet.
    pub frames: usize,
}

impl VorbisBufferSizes {
    /// Inspect a Vorbis I mono or stereo identification packet.
    ///
    /// # Errors
    /// Returns an error for malformed or unsupported identification headers.
    pub fn parse(packet: &[u8]) -> Result<Self> {
        let id = read_ident_header(packet)?;
        Self::from_ident(&id, Layout::Combined)
    }

    /// Size a [`VorbisStreamDecoder`] and its [`VorbisScratch`], in that
    /// order. For two streams, take the larger of each scratch length.
    /// Both results report the same maximum output length per plane.
    ///
    /// # Errors
    /// Returns an error for malformed or unsupported identification headers.
    pub fn parse_split(packet: &[u8]) -> Result<(Self, Self)> {
        let id = read_ident_header(packet)?;
        let stream = Self::from_ident(&id, Layout::Stream)?;
        Ok((
            stream,
            Self::scratch(usize::from(id.n_channels), 1 << id.bs1_exp),
        ))
    }

    // For a block of L samples, each channel needs L/2 floor values
    // plus L/2 residues and L/2 interleave words. The latter two
    // regions become a complete inverse MDCT output after coupling.
    fn scratch(channels: usize, long: usize) -> Self {
        let bins = channels * (long / 2);
        Self {
            samples: 3 * bins,
            transform: long / 4,
            partitions: bins,
            frames: long / 2,
        }
    }

    fn from_ident(id: &IdentHeader, layout: Layout) -> Result<Self> {
        let channels = usize::from(id.n_channels);
        if channels > 2 {
            return unsupported_error("vorbis: frame decoder supports mono and stereo");
        }
        // Identification limits both lengths to 64..=8192. Retain
        // the two half windows, one quarter of history per channel,
        // two sets of rotations, and one set of shared FFT roots.
        let short = 1 << id.bs0_exp;
        let long = 1 << id.bs1_exp;
        let mut sizes = Self {
            samples: (short + long) / 2 + channels * (long / 4),
            transform: short / 4 + long / 4 + long / 8,
            partitions: 0,
            frames: long / 2,
        };
        if let Layout::Combined = layout {
            let scratch = Self::scratch(channels, long);
            sizes.samples += scratch.samples;
            sizes.transform += scratch.transform;
            sizes.partitions = scratch.partitions;
        }
        Ok(sizes)
    }
}

enum Layout {
    Combined,
    Stream,
}

/// Borrow these three buffers for one packet. Contents may be arbitrary
/// on entry. No decoder state or output borrows them after a call.
#[derive(Debug)]
pub struct VorbisScratch<'a> {
    /// Floor, residue, interleave, and inverse MDCT output.
    pub samples: &'a mut [f32],
    /// Complex FFT work for one channel.
    pub transform: &'a mut [Complex<f32>],
    /// Residue classification bytes.
    pub partitions: &'a mut [u8],
}

#[cfg(feature = "alloc")]
use super::compact::{BookStorage, CachedBook};
#[cfg(feature = "alloc")]
use crate::{try_buffer, try_filled};
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
use wavegraph_codec::AudioSpec;

// Reborrow the planes for each call. The decoder can move freely into a
// worker without storing pointers into itself, even when it owns the data.
enum Storage<'a, const C: usize> {
    Borrowed(&'a [u8], VorbisWorkspace<'a, C>),
    #[cfg(feature = "alloc")]
    Owned {
        data: Vec<u8>,
        // A single setup block. Vec permits fallible allocation on stable Rust.
        setup: Vec<VorbisSetupStorage<C>>,
        books: Vec<VorbisBook>,
        nodes: Vec<[u16; 2]>,
        samples: Vec<f32>,
        transform: Vec<Complex<f32>>,
        partitions: Vec<u8>,
    },
}

impl<const C: usize> Storage<'_, C> {
    fn view(&mut self) -> (&[u8], VorbisWorkspace<'_, C>) {
        match self {
            Self::Borrowed(data, work) => (
                data,
                VorbisWorkspace {
                    setup: work.setup,
                    books: work.books,
                    nodes: work.nodes,
                    samples: work.samples,
                    transform: work.transform,
                    partitions: work.partitions,
                },
            ),
            #[cfg(feature = "alloc")]
            Self::Owned {
                data,
                setup,
                books,
                nodes,
                samples,
                transform,
                partitions,
            } => (
                data,
                VorbisWorkspace {
                    setup: &mut setup[0],
                    books,
                    nodes,
                    samples,
                    transform,
                    partitions,
                },
            ),
        }
    }
}

/// One stream's setup, windows, rotations, and overlap. Alternating streams
/// can share the same packet buffers without copying persistent state.
#[derive(Debug)]
pub struct VorbisStreamDecoder<'w, const C: usize>(VorbisFrameDecoder<'w, C>);

impl<'w, const C: usize> VorbisStreamDecoder<'w, C> {
    /// Use the first result from [`VorbisBufferSizes::parse_split`] for
    /// `work`. Pass `&mut []` for its partitions, which live in scratch.
    ///
    /// # Errors
    /// Returns an error for unsupported streams, invalid headers, or short storage.
    pub fn try_new(
        identification: &[u8],
        setup_packet: &'w [u8],
        work: VorbisWorkspace<'w, C>,
    ) -> Result<Self> {
        let data = super::compact::setup_payload(setup_packet)?;
        VorbisFrameDecoder::open(
            identification,
            Storage::Borrowed(data, work),
            Layout::Stream,
        )
        .map(Self)
    }

    /// Native sample rate and channel count.
    #[must_use]
    pub fn spec(&self) -> AudioSpec {
        self.0.spec()
    }

    /// Maximum decoded frames per plane.
    #[must_use]
    pub fn max_frames(&self) -> usize {
        self.0.max_frames()
    }

    /// Inspect the mode without modifying overlap.
    ///
    /// # Errors
    /// Returns an error for a non-audio packet or an unknown mode.
    pub fn block_size(&self, first: u8) -> Result<usize> {
        self.0.block_size(first)
    }

    /// Discard this stream's overlap after a seek.
    pub fn reset(&mut self) {
        self.0.reset();
    }

    /// Decode with software and borrowed packet storage. The first
    /// successful packet after opening or resetting returns zero frames.
    ///
    /// # Errors
    /// Returns an error on invalid input or insufficient output or scratch.
    /// A short buffer leaves both output and overlap untouched.
    pub fn decode_with_scratch(
        &mut self,
        packet: &[u8],
        out: &mut [&mut [f32]],
        scratch: &mut VorbisScratch<'_>,
    ) -> Result<usize> {
        self.0.software(packet, out, Some(scratch))
    }

    /// Decode with borrowed packet storage and an exclusive forward FFT.
    ///
    /// # Errors
    /// As for [`Self::decode_with_scratch`]. Unsupported lengths and backend
    /// failures also leave both output and overlap untouched.
    pub fn decode_with_scratch_and_fft<F: ForwardFft + ?Sized>(
        &mut self,
        packet: &[u8],
        out: &mut [&mut [f32]],
        scratch: &mut VorbisScratch<'_>,
        fft: &mut F,
    ) -> core::result::Result<usize, DecodeError<F::Error>> {
        self.0.external(packet, out, Some(scratch), fft)
    }
}

/// A Vorbis I decoder with room for C floors, mappings, and residues.
/// Use 64 for the maximum counts, or a smaller bound on constrained devices.
pub struct VorbisFrameDecoder<'w, const C: usize> {
    #[cfg(feature = "alloc")]
    cache: Vec<CachedBook>,
    ident: IdentHeader,
    storage: Storage<'w, C>,
    modes: [Mode; 64],
    num_modes: usize,
    num_nodes: usize,
    num_books: usize,
    previous: Option<bool>,
}

#[cfg(feature = "alloc")]
impl<const C: usize> VorbisFrameDecoder<'static, C> {
    /// Copy the setup packet and allocate all buffers at stream open.
    ///
    /// The packed payload, descriptors, nodes, and caches share a 16 MiB
    /// budget. The fixed setup block and audio buffers are separate.
    ///
    /// # Errors
    /// Returns an error for invalid headers, an unsupported setup, or a
    /// failed buffer reservation.
    pub fn try_new_owned(identification: &[u8], setup_packet: &[u8]) -> Result<Self> {
        let sizes = VorbisBufferSizes::parse(identification)?;
        let payload = super::compact::setup_payload(setup_packet)?;
        let plan = BookStorage::owned(payload)?;
        let mut data = try_buffer(payload.len())?;
        data.extend_from_slice(payload);
        let mut setup = try_buffer(1)?;
        setup.push(VorbisSetupStorage::new());
        let mut decoder = Self::open(
            identification,
            Storage::Owned {
                data,
                setup,
                books: try_filled(plan.books, VorbisBook::EMPTY)?,
                nodes: try_filled(plan.nodes, [0; 2])?,
                samples: try_filled(sizes.samples, 0.)?,
                transform: try_filled(sizes.transform, Complex::default())?,
                partitions: try_filled(sizes.partitions, 0)?,
            },
            Layout::Combined,
        )?;
        let (data, work) = decoder.storage.view();
        decoder.cache = CachedBook::build(work.books, work.nodes, data, plan.remaining)?;
        Ok(decoder)
    }
}
impl<'w, const C: usize> VorbisFrameDecoder<'w, C> {
    /// Get the transform block size from the first byte of an audio packet. Ogg readers use
    /// this to establish the granule position of the first page without decoding it twice.
    ///
    /// # Errors
    /// Returns an error for a non-audio packet or an unknown mode.
    pub fn block_size(&self, first: u8) -> Result<usize> {
        let mode = self.packet_mode(first)?;
        let exp = if mode.block_flag {
            self.ident.bs1_exp
        } else {
            self.ident.bs0_exp
        };
        Ok(1 << exp)
    }

    fn packet_mode(&self, first: u8) -> Result<Mode> {
        if first & 1 != 0 {
            return decode_error("vorbis: expected audio packet");
        }
        let mask = (1 << ilog((self.num_modes - 1) as u32)) - 1;
        let index = usize::from((first >> 1) & mask);
        self.modes[..self.num_modes]
            .get(index)
            .copied()
            .ok_or(Error::DecodeError("vorbis: invalid mode"))
    }

    /// Initialize from the identification and setup packets of a Vorbis logical stream.
    ///
    /// # Errors
    /// Returns an error for invalid headers, an unsupported setup, or insufficient storage.
    pub fn try_new(
        identification: &[u8],
        setup_packet: &'w [u8],
        work: VorbisWorkspace<'w, C>,
    ) -> Result<Self> {
        Self::open(
            identification,
            Storage::Borrowed(super::compact::setup_payload(setup_packet)?, work),
            Layout::Combined,
        )
    }

    fn open(identification: &[u8], mut storage: Storage<'w, C>, layout: Layout) -> Result<Self> {
        let (data, work) = storage.view();
        let ident = read_ident_header(identification)?;
        let sizes = VorbisBufferSizes::from_ident(&ident, layout)?;
        if work.samples.len() < sizes.samples
            || work.transform.len() < sizes.transform
            || work.partitions.len() < sizes.partitions
        {
            return Err(Error::LimitError("vorbis: DSP workspace too short"));
        }
        let mut bs = BitReaderRtl::new(data);
        let book_count = bs.read_bits_leq32(8)? as usize + 1;
        let books = work
            .books
            .get_mut(..book_count)
            .ok_or(Error::LimitError("vorbis: codebook descriptors"))?;
        let mut next = 0;
        for book in books.iter_mut() {
            *book = VorbisBook::read(&mut bs, data, work.nodes, &mut next)?;
        }
        read_time_domain_transforms(&mut bs)?;
        let nchan = usize::from(ident.n_channels);
        let nf = bs.read_bits_leq32(6)? as usize + 1;
        for slot in work
            .setup
            .floors
            .get_mut(..nf)
            .ok_or(Error::LimitError("vorbis: floor storage"))?
        {
            *slot = Some(match bs.read_bits_leq32(16)? {
                0 => FloorConfig::Zero(Floor0::read(
                    &mut bs,
                    ident.bs0_exp,
                    ident.bs1_exp,
                    book_count,
                )?),
                1 => FloorConfig::One(Floor1::read(&mut bs, book_count)?),
                _ => return decode_error("vorbis: unknown floor type"),
            });
        }
        let nr = bs.read_bits_leq32(6)? as usize + 1;
        for slot in work
            .setup
            .residues
            .get_mut(..nr)
            .ok_or(Error::LimitError("vorbis: residue storage"))?
        {
            let kind = bs.read_bits_leq32(16)? as u16;
            if kind > 2 {
                return decode_error("vorbis: unknown residue type");
            }
            *slot = Some(ResidueSetup::read(&mut bs, kind, book_count)?);
        }
        let nm = bs.read_bits_leq32(6)? as usize + 1;
        for slot in work
            .setup
            .mappings
            .get_mut(..nm)
            .ok_or(Error::LimitError("vorbis: mapping storage"))?
        {
            *slot = Some(StereoMapping::parse(&mut bs, nchan, nf, nr)?);
        }
        let num_modes = bs.read_bits_leq32(6)? as usize + 1;
        let mut modes = [Mode::default(); 64];
        for slot in &mut modes[..num_modes] {
            *slot = read_mode(&mut bs, nm as u8)?;
        }
        if !bs.read_bool()? {
            return decode_error("vorbis: setup framing flag");
        }

        let l = 1 << ident.bs1_exp;
        let s = 1 << ident.bs0_exp;
        let (win0, rest) = work.samples.split_at_mut(s / 2);
        let (win1, pcm) = rest.split_at_mut(l / 2);
        fill_window(win0);
        fill_window(win1);
        let (rot0, rest) = work.transform.split_at_mut(s / 4);
        let (rot1, rest) = rest.split_at_mut(l / 4);
        let (roots, _) = rest.split_at_mut(l / 8);
        fill_imdct_rotations(rot0, 1.0);
        fill_imdct_rotations(rot1, 1.0);
        fill_fft_roots(roots);
        // Only history can be read before being overwritten. The
        // spectral and time-domain scratch may contain arbitrary data.
        pcm[..nchan * (l / 4)].fill(0.0);
        Ok(Self {
            #[cfg(feature = "alloc")]
            cache: Vec::new(),
            ident,
            storage,
            modes,
            num_modes,
            num_nodes: next,
            num_books: book_count,
            previous: None,
        })
    }

    /// Native sample rate and channel count.
    #[must_use]
    pub fn spec(&self) -> AudioSpec {
        AudioSpec {
            rate: self.ident.sample_rate,
            channels: usize::from(self.ident.n_channels),
        }
    }

    /// Maximum decoded frames per plane, half of the longest block.
    #[must_use]
    pub fn max_frames(&self) -> usize {
        1 << (self.ident.bs1_exp - 1)
    }

    /// Clear the overlap history without reparsing the setup packet.
    pub fn reset(&mut self) {
        let (_, work) = self.storage.view();
        let windows = (1 << (self.ident.bs0_exp - 1)) + (1_usize << (self.ident.bs1_exp - 1));
        let history = usize::from(self.ident.n_channels) << (self.ident.bs1_exp - 2);
        work.samples[windows..windows + history].fill(0.0);
        self.previous = None;
    }

    /// Reconstruct a complete audio packet. The first packet seeds the overlap
    /// buffer and returns zero. The next packet emits one quarter of the sum
    /// of consecutive block lengths (Vorbis I, section 4.3).
    ///
    /// # Errors
    /// Returns an error on invalid data or insufficient output space.
    pub fn decode_into(&mut self, packet: &[u8], out: &mut [&mut [f32]]) -> Result<usize> {
        self.software(packet, out, None)
    }

    fn software(
        &mut self,
        packet: &[u8],
        out: &mut [&mut [f32]],
        scratch: Option<&mut VorbisScratch<'_>>,
    ) -> Result<usize> {
        self.decode(packet, out, scratch, |bins, pcm, work, rotations, roots| {
            imdct_with_scratch(bins, pcm, work, rotations, roots)
                .map_err(|error| error.map_backend(|never| match never {}))
        })
        .map_err(DecodeError::into_codec_error)
    }

    /// Decode with an exclusive, unnormalized forward complex FFT.
    /// The FFT length is one quarter of the Vorbis block length.
    ///
    /// # Errors
    ///
    /// In addition to [`Self::decode_into`] errors, rejects a resource
    /// that cannot process both window sizes and preserves backend failures.
    /// A transform error leaves all output planes and overlap unchanged.
    pub fn decode_into_with_fft<F: ForwardFft + ?Sized>(
        &mut self,
        packet: &[u8],
        out: &mut [&mut [f32]],
        fft: &mut F,
    ) -> core::result::Result<usize, DecodeError<F::Error>> {
        self.external(packet, out, None, fft)
    }

    fn external<F: ForwardFft + ?Sized>(
        &mut self,
        packet: &[u8],
        out: &mut [&mut [f32]],
        scratch: Option<&mut VorbisScratch<'_>>,
        fft: &mut F,
    ) -> core::result::Result<usize, DecodeError<F::Error>> {
        // Each N-sample window has N/2 spectral coefficients. The first
        // rotation combines adjacent pairs into N/4 complex values.
        for exp in [self.ident.bs0_exp, self.ident.bs1_exp] {
            if !fft.supports((1usize << exp) / 4) {
                return Err(TransformError::UnsupportedLength.into());
            }
        }
        self.decode(packet, out, scratch, |bins, pcm, work, rotations, _| {
            try_imdct_with_fft(bins, pcm, work, rotations, |block| fft.forward(block))
        })
    }

    fn decode<E>(
        &mut self,
        packet: &[u8],
        out: &mut [&mut [f32]],
        borrowed: Option<&mut VorbisScratch<'_>>,
        mut inverse: impl FnMut(
            &[f32],
            &mut [f32],
            &mut [Complex<f32>],
            &[Complex<f32>],
            &[Complex<f32>],
        ) -> core::result::Result<(), TransformError<E>>,
    ) -> core::result::Result<usize, DecodeError<E>> {
        let first = packet
            .first()
            .copied()
            .ok_or(Error::DecodeError("vorbis: empty packet"))?;
        let mode = self.packet_mode(first)?;
        let mut bs = BitReaderRtl::new(packet);
        let window_flags = if mode.block_flag { 2 } else { 0 };
        bs.ignore_bits(1 + ilog((self.num_modes - 1) as u32) + window_flags)?;
        let exp = if mode.block_flag {
            self.ident.bs1_exp
        } else {
            self.ident.bs0_exp
        };
        let n = 1usize << exp;
        let prev = self.previous.unwrap_or(mode.block_flag);
        let previous_block = 1usize
            << if prev {
                self.ident.bs1_exp
            } else {
                self.ident.bs0_exp
            };
        let frames = (n + previous_block) / 4;
        let nchan = usize::from(self.ident.n_channels);
        let mut planes: [&mut [f32]; 2] = Default::default();
        {
            let mut iter = out.iter_mut();
            for p in &mut planes[..nchan] {
                *p = iter
                    .next()
                    .and_then(|p| p.get_mut(..frames))
                    .ok_or(Error::LimitError("vorbis: output plane too short"))?;
            }
        }
        let (data, work) = self.storage.view();
        let books = CompactBooks {
            #[cfg(feature = "alloc")]
            cache: &self.cache,
            descriptors: &work.books[..self.num_books],
            nodes: &work.nodes[..self.num_nodes],
            data,
        };

        // The two windows and the transform tables stay resident. The rest
        // is a quarter-block of history per channel and packet scratch.
        let l = 1 << self.ident.bs1_exp;
        let s = 1 << self.ident.bs0_exp;
        let (win0, rest) = work.samples.split_at_mut(s / 2);
        let (win1, samples) = rest.split_at_mut(l / 2);
        let (rot0, rest) = work.transform.split_at_mut(s / 4);
        let (rot1, rest) = rest.split_at_mut(l / 4);
        let (roots, scratch) = rest.split_at_mut(l / 8);
        // Keep history at a fixed offset across block size changes.
        // Pack short packets tightly so all hot slices use the same
        // active length, even when the caller supplied extra storage.
        let (history, packet_work) = samples.split_at_mut(nchan * (l / 4));
        // The combined constructor validated its packet storage at
        // setup. Check external buffers before reading either floor.
        let (packet_work, scratch, partitions) = if let Some(buf) = borrowed {
            let sizes = VorbisBufferSizes::scratch(nchan, l);
            if buf.samples.len() < sizes.samples
                || buf.transform.len() < sizes.transform
                || buf.partitions.len() < sizes.partitions
            {
                return Err(Error::LimitError("vorbis: packet scratch too short").into());
            }
            (&mut *buf.samples, &mut *buf.transform, &mut *buf.partitions)
        } else {
            (packet_work, scratch, work.partitions)
        };
        let (floors, time) = packet_work.split_at_mut(nchan * (n / 2));
        let time = &mut time[..nchan * n];
        let (interleave, residues) = time.split_at_mut(nchan * (n / 2));
        let mut spectra = floors.chunks_exact_mut(n / 2);
        let mut residuals = residues.chunks_exact_mut(n / 2);
        let mut channels: [_; 2] = core::array::from_fn(|_| DspChannel {
            floor: spectra.next().unwrap_or_default(),
            residue: residuals.next().unwrap_or_default(),
            do_not_decode: false,
        });
        let mapping = work.setup.mappings[usize::from(mode.mapping)]
            .as_ref()
            .ok_or(Error::DecodeError("vorbis: missing mapping"))?;
        let channels = &mut channels[..nchan];
        for (ch, &mux) in channels.iter_mut().zip(&mapping.mux[..nchan]) {
            let submap = &mapping.submaps[usize::from(mux)];
            let config = work.setup.floors[usize::from(submap.floor)]
                .as_mut()
                .ok_or(Error::DecodeError("vorbis: missing floor"))?;
            let floor = config.floor();
            floor.read_channel(&mut bs, &books)?;
            ch.do_not_decode = floor.is_unused();
            if ch.do_not_decode {
                ch.floor.fill(0.0);
            } else {
                floor.synthesis(exp, ch.floor)?;
            }
        }
        if mapping.steps != 0 && channels[0].do_not_decode != channels[1].do_not_decode {
            channels[0].do_not_decode = false;
            channels[1].do_not_decode = false;
        }
        for (i, sub) in mapping.submaps[..mapping.num_submaps].iter().enumerate() {
            let selected = mapping.channels(i, nchan);
            let residue = work.setup.residues[usize::from(sub.residue)]
                .as_ref()
                .ok_or(Error::DecodeError("vorbis: missing residue"))?;
            residue.decode(
                &mut bs,
                exp,
                &books,
                &mut channels[selected],
                partitions,
                interleave,
            )?;
        }
        for step in (0..mapping.steps).rev() {
            let (left, right) = channels.split_at_mut(1);
            let (m, a) = if (mapping.coupling[step / 8] >> (step & 7)) & 1 == 0 {
                (&mut left[0], &mut right[0])
            } else {
                (&mut right[0], &mut left[0])
            };
            for (m, a) in m.residue.iter_mut().zip(&mut *a.residue) {
                (*m, *a) = if *m > 0.0 {
                    if *a > 0.0 {
                        (*m, *m - *a)
                    } else {
                        (*m + *a, *m)
                    }
                } else if *a > 0.0 {
                    (*m, *m + *a)
                } else {
                    (*m - *a, *m)
                };
            }
        }
        // Finish both spectra before reclaiming the interleave and
        // residue planes. A full time block now fits per channel.
        for ch in channels {
            if !ch.do_not_decode {
                for (f, &r) in ch.floor.iter_mut().zip(&*ch.residue) {
                    *f *= r;
                }
            }
        }
        let rot = if mode.block_flag { rot1 } else { rot0 };
        let bins = floors.chunks_exact(n / 2);
        let blocks = time.chunks_exact_mut(n);
        debug_assert_eq!(bins.len(), blocks.len());
        for (spectrum, block) in bins.zip(blocks) {
            inverse(spectrum, block, &mut scratch[..n / 4], rot, roots)?;
        }

        // Publish neither output nor history until both transforms
        // succeed. Retrying this packet reconstructs all scratch.
        let window = if mode.block_flag && prev { win1 } else { win0 };
        let tails = history.chunks_exact_mut(l / 4);
        let blocks = time.chunks_exact(n);
        debug_assert_eq!(tails.len(), nchan);
        debug_assert_eq!(blocks.len(), nchan);
        for ((tail, block), plane) in tails.zip(blocks).zip(&mut planes[..nchan]) {
            synth(tail, previous_block, block, window, plane);
        }
        let first = self.previous.is_none();
        self.previous = Some(mode.block_flag);
        Ok(if first { 0 } else { frames })
    }
}

impl<const C: usize> core::fmt::Debug for VorbisSetupStorage<C> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VorbisSetupStorage")
            .field("capacity", &C)
            .finish_non_exhaustive()
    }
}

impl<const C: usize> core::fmt::Debug for VorbisWorkspace<'_, C> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VorbisWorkspace")
            .field("books", &self.books.len())
            .field("nodes", &self.nodes.len())
            .finish_non_exhaustive()
    }
}

impl<const C: usize> core::fmt::Debug for VorbisFrameDecoder<'_, C> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VorbisFrameDecoder")
            .field("spec", &self.spec())
            .field("modes", &self.num_modes)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submap_indices_use_the_setup_counts() -> Result<()> {
        // Mapping type 0, one submap, no coupling. Skip the time
        // selector, then read floor 63 and residue 62 across bytes.
        let data = [0, 0, 0, 0xf0, 0xe3, 3];
        let parse = |nf, nr| StereoMapping::parse(&mut BitReaderRtl::new(&data), 2, nf, nr);
        let mapping = parse(64, 63)?;
        assert_eq!(mapping.channels(0, 1), 0..1);
        assert_eq!(mapping.channels(0, 2), 0..2);
        assert_eq!(mapping.channels(1, 2), 0..0);
        let sub = mapping.submaps[0];
        assert_eq!((sub.floor, sub.residue), (63, 62));
        let split = StereoMapping {
            mux: [1, 0],
            ..mapping
        };
        assert_eq!(split.channels(1, 2), 0..1);
        assert_eq!(split.channels(0, 2), 1..2);
        assert!(parse(63, 63).is_err());
        assert!(parse(64, 62).is_err());
        Ok(())
    }
}
