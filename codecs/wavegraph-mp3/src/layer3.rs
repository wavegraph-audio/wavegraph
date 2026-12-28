// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reconstruct one or two granules from the main-data reservoir, then run
//! the hybrid and polyphase synthesis filters in chronological order.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "A packet has at most four 12-bit part lengths, 511 bytes of history, and 576 spectral lines per channel and granule."
)]

use wavegraph_codec::{BitReader, Result, decode_error};

mod bitstream;
mod codebooks;
mod common;
mod hybrid_synthesis;
mod requantize;
mod stereo;
mod tables {
    include!(concat!(env!("OUT_DIR"), "/coefficients.rs"));
}

use crate::{common::*, synthesis};

use common::BlockType;

/// MPEG-1 side information has a nine-bit `main_data_begin` offset
/// (ISO/IEC 11172-3, section 2.4.1.7). MPEG-2 and 2.5 use eight bits.
/// Only the last 511 unread bytes can be referenced by a later frame.
const LOOKBACK: usize = (1 << 9) - 1;

struct BitReservoir {
    buf: [u8; LOOKBACK],
    len: u16,
}

impl BitReservoir {
    const fn new() -> Self {
        Self {
            buf: [0; LOOKBACK],
            len: 0,
        }
    }

    fn clear(&mut self) {
        self.len = 0;
    }

    /// Join the requested history and current packet while the first
    /// granule's PCM plane is unused. Report missing history in bits so
    /// a decoder starting midstream can skip the affected granules.
    fn main_data<'a>(&self, offset: u16, packet: &'a [u8], pcm: &'a mut [f32]) -> (&'a [u8], u32) {
        let keep = offset.min(self.len);
        let missing = 8 * u32::from(offset - keep);
        if keep == 0 {
            return (packet, missing);
        }

        // Even a mono, single-granule output has 2,304 writable bytes.
        // The complete packet plus the maximum lookback fits there.
        const { assert!(crate::Mp3FrameInfo::MAX_FRAME_LEN + LOOKBACK <= 576 * size_of::<f32>()) };
        let work = bytemuck::cast_slice_mut::<f32, u8>(&mut pcm[..576]);
        let (prefix, rest) = work.split_at_mut(usize::from(keep));
        prefix.copy_from_slice(&self.buf[usize::from(self.len - keep)..usize::from(self.len)]);
        rest[..packet.len()].copy_from_slice(packet);
        (&work[..usize::from(keep) + packet.len()], missing)
    }

    /// Retain the suffix both unread by this frame and reachable by the next.
    fn retain(&mut self, data: &[u8], consumed: usize) {
        let keep = data.len().saturating_sub(consumed).min(LOOKBACK);
        self.buf[..keep].copy_from_slice(&data[data.len() - keep..]);
        self.len = u16::try_from(keep).expect("at most 511 bytes of history");
    }
}

/// `FrameData` contains the side_info and main_data portions of a MPEG audio frame.
#[derive(Default, Debug)]
struct FrameData {
    /// The byte offset into the bit reservoir indicating the location of the first bit of main_data.
    /// If 0, main_data begins after the side_info of this frame.
    main_data_begin: u16,
    /// Scale factor selector information, per channel. Each channel has 4 groups of bands that may
    /// be scaled in each granule. Scale factors may optionally be used by both granules to save
    /// bits. Bands that share scale factors for both granules are indicated by a true. Otherwise,
    /// each granule must store its own set of scale factors.
    ///
    /// Mapping of array indices to bands [0..6, 6..11, 11..16, 16..21].
    scfsi: [[bool; 4]; 2],
    /// The granules.
    granules: [Granule; 2],
}

impl FrameData {
    /// Get a mutable slice to the granule(s) in side_info. For MPEG1, a slice of 2 granules are
    /// returned. For MPEG2/2.5, a single granule slice is returned.
    #[inline(always)]
    fn granules_mut(&mut self, version: MpegVersion) -> &mut [Granule] {
        match version {
            MpegVersion::Mpeg1 => &mut self.granules[..2],
            _ => &mut self.granules[..1],
        }
    }
}

#[derive(Default, Debug)]
struct Granule {
    /// Channels in the granule.
    channels: [GranuleChannel; 2],
}

#[derive(Debug)]
struct GranuleChannel {
    /// Total number of bits used for scale factors (part2) and Huffman encoded data (part3).
    part2_3_length: u16,
    /// HALF the number of samples in the big_values partition (sum of all samples in
    /// `region[0..3]`).
    big_values: u16,
    /// Logarithmic quantization step size.
    global_gain: u8,
    /// Depending on the MPEG version, `scalefac_compress` determines how many bits are allocated
    /// per scale factor.
    ///
    /// - For MPEG1 bitstreams, `scalefac_compress` is a 4-bit index into
    ///   `SCALE_FACTOR_SLEN[0..16]` to obtain a number of bits per scale factor pair.
    ///
    /// - For MPEG2/2.5 bitstreams, `scalefac_compress` is a 9-bit value that decodes into
    ///   `slen[0..3]` (referred to as slen1-4 in the standard) for the number of bits per scale
    ///   factor, and depending on which range the value falls into, for which bands.
    scalefac_compress: u16,
    /// Indicates the block type (type of window) for the channel in the granule.
    block_type: BlockType,
    /// Gain factors for region[0..3] in big_values. Each gain factor has a maximum value of 7
    /// (3 bits).
    subblock_gain: [u8; 3],
    /// The Huffman table to use for decoding `region[0..3]` of big_values.
    table_select: [u8; 3],
    /// The index of the first sample in region1 of big_values.
    region1_start: usize,
    /// The index of the first sample in region2 of big_values.
    region2_start: usize,
    /// Indicates if the pre-emphasis amount for each scale factor band should be added on to each
    /// scale factor before requantization.
    preflag: bool,
    /// A 0.5x (false) or 1x (true) multiplier for scale factors.
    scalefac_scale: bool,
    /// Use Huffman Quads table A (0) or B (1), for decoding the count1 partition.
    count1table_select: u8,
    /// Long (scalefac_l) and short (scalefac_s) window scale factor bands. Must be interpreted
    /// based on the block type of the granule.
    ///
    /// For `block_type == BlockType::Short { is_mixed: false }`:
    ///   - `scalefac_s[0..36]` -> `scalefacs[0..36]`
    ///
    /// For `block_type == BlockType::Short { is_mixed: true }`:
    ///   - `scalefac_l[0..8]`  -> `scalefacs[0..8]`
    ///   - `scalefac_s[0..27]` -> `scalefacs[8..35]`
    ///
    /// For `block_type != BlockType::Short { .. }`:
    ///   - `scalefac_l[0..21]` -> `scalefacs[0..21]`
    ///
    /// Note: The standard doesn't explicitly call it out, but for Short blocks, there are three
    ///       additional scale factors, `scalefacs[36..39]`, that are always 0 and are not
    ///       transmitted in the bitstream.
    ///
    /// For MPEG1, and MPEG2 without intensity stereo coding, a scale factor will not exceed 4 bits
    /// in length (maximum value 15). For MPEG2 with intensity stereo, a scale factor will not
    /// exceed 5 bits (maximum value 31) in length.
    scalefacs: [u8; 39],
    /// The starting sample index of the rzero partition, or the count of big_values and count1
    /// samples.
    rzero: usize,
}

impl Default for GranuleChannel {
    fn default() -> Self {
        GranuleChannel {
            part2_3_length: 0,
            big_values: 0,
            global_gain: 0,
            scalefac_compress: 0,
            block_type: BlockType::Long,
            subblock_gain: [0; 3],
            table_select: [0; 3],
            region1_start: 0,
            region2_start: 0,
            preflag: false,
            scalefac_scale: false,
            count1table_select: 0,
            scalefacs: [0; 39],
            rzero: 0,
        }
    }
}

// MPEG-1 carries two granules, each with up to two channels of 576 spectral lines.
// MPEG-2 and 2.5 use only the first granule.
pub const SCRATCH_LEN: usize = 2 * 2 * 576;

/// Only the reservoir and the two filter histories survive a packet boundary.
pub struct Layer3 {
    overlap: [[hybrid_synthesis::Tail; 32]; 2],
    synthesis: [synthesis::SynthesisState; 2],
    reservoir: BitReservoir,
}

pub struct Frame<'a> {
    state: &'a mut Layer3,
    samples: [[&'a mut [f32; 576]; 2]; 2],
}

impl Layer3 {
    pub const fn new() -> Self {
        Self {
            overlap: [[hybrid_synthesis::Tail::Empty; 32]; 2],
            synthesis: [const { synthesis::SynthesisState::new() }; 2],
            reservoir: BitReservoir::new(),
        }
    }

    pub fn reset(&mut self) {
        for state in &mut self.synthesis {
            state.reset();
        }
        self.overlap.fill([hybrid_synthesis::Tail::Empty; 32]);
        self.reservoir.clear();
    }

    /// Borrow each channel directly from the caller's flat workspace. The Huffman reader
    /// zeroes the unused suffix of each spectrum, and reservoir underflow clears skipped
    /// granules. Neither path reads samples left by a previous packet.
    pub fn with_scratch<'a>(&'a mut self, scratch: &'a mut [f32; SCRATCH_LEN]) -> Frame<'a> {
        let ([left0, right0, left1, right1], _) = scratch.as_chunks_mut::<576>() else {
            unreachable!("SCRATCH_LEN holds exactly four spectra")
        };
        Frame {
            state: self,
            samples: [[left0, right0], [left1, right1]],
        }
    }
}

impl Frame<'_> {
    /// Reads the main_data portion of a MPEG audio frame from a `BitStream` into `FrameData`.
    fn read_main_data(
        &mut self,
        header: &FrameHeader,
        main_data: &[u8],
        underflow_bits: u32,
        frame_data: &mut FrameData,
    ) -> Result<usize> {
        let mut part2_3_begin = 0u32;
        let mut part2_3_skipped = 0;

        for gr in 0..header.n_granules() {
            // If the reservoir underflowed (i.e., main_data_begin references bits not present in the
            // reservoir) then skip the granule(s) the missing bits would belong to.
            if part2_3_skipped < underflow_bits {
                // Zero the samples in the granule channel(s) and sum the part2/3 bits that were
                // skipped.
                for ch in 0..header.n_channels() {
                    requantize::zero(self.samples[gr][ch]);
                    part2_3_skipped +=
                        u32::from(frame_data.granules[gr].channels[ch].part2_3_length);
                }

                // Adjust the start position of the next granule in the buffer of main data that is
                // available.
                if part2_3_skipped > underflow_bits {
                    part2_3_begin = part2_3_skipped - underflow_bits;
                }

                // Continue at the next granule.
                continue;
            }

            for ch in 0..header.n_channels() {
                let byte_index = (part2_3_begin >> 3) as usize;

                // Create a bit reader at the expected starting bit position.
                let mut bs = if byte_index <= main_data.len() {
                    let mut bs = BitReader::new(&main_data[byte_index..]);

                    let bit_index = part2_3_begin & 0x7;

                    if bit_index > 0 {
                        bs.ignore_bits(bit_index)?;
                    }

                    bs
                } else {
                    return decode_error("mp3: invalid main_data offset");
                };

                // Read the scale factors (part2) and get the number of bits read.
                let part2_len = if header.is_mpeg1() {
                    bitstream::read_scale_factors_mpeg1(&mut bs, gr, ch, frame_data)
                } else {
                    bitstream::read_scale_factors_mpeg2(
                        &mut bs,
                        ch > 0 && header.is_intensity_stereo(),
                        &mut frame_data.granules[gr].channels[ch],
                    )
                }?;

                let part2_3_length = u32::from(frame_data.granules[gr].channels[ch].part2_3_length);

                // The part2 length must be less than or equal to the part2_3_length.
                if part2_len > part2_3_length {
                    return decode_error("mp3: part2_3_length is not valid");
                }

                // The Huffman code length (part3).
                let part3_len = part2_3_length - part2_len;

                // Decode the Huffman coded spectral samples and get the starting index of the rzero
                // partition.
                frame_data.granules[gr].channels[ch].rzero = requantize::read_huffman_samples(
                    &mut bs,
                    &frame_data.granules[gr].channels[ch],
                    part3_len,
                    self.samples[gr][ch],
                )?;

                part2_3_begin += part2_3_length;
            }
        }

        Ok(part2_3_begin.div_ceil(8) as usize)
    }

    // Both paths consume the same bits and retain the same unread suffix.
    // A priming packet can discard its spectra after this point.
    fn read_packet(
        &mut self,
        buf: &[u8],
        header: &FrameHeader,
        work: &mut [f32],
        frame_data: &mut FrameData,
    ) -> Result<()> {
        let mut bs = BitReader::new(buf);

        // A bad packet breaks the chain of back-references. Keep
        // history only after both side and main data decode cleanly.
        let side_info_len = bitstream::read_side_info(&mut bs, header, frame_data)
            .inspect_err(|_| self.state.reservoir.clear())?;
        let offset = frame_data.main_data_begin;
        let body = &buf[side_info_len..];
        let (data, missing) = self.state.reservoir.main_data(offset, body, work);
        let consumed = self
            .read_main_data(header, data, missing, frame_data)
            .inspect_err(|_| self.state.reservoir.clear())?;
        self.state.reservoir.retain(data, consumed);
        Ok(())
    }

    pub fn prime(&mut self, buf: &[u8], header: &FrameHeader, work: &mut [f32]) -> Result<()> {
        self.read_packet(buf, header, work, &mut FrameData::default())
    }

    // Inlining this entire frame into the packet wrapper increased
    // instruction counts on all three pi32v2 FFT benchmark streams.
    #[cfg_attr(target_arch = "pi32v2", inline(never))]
    pub fn decode(
        &mut self,
        buf: &[u8],
        header: &FrameHeader,
        out: &mut [&mut [f32]],
        mut dct4: impl FnMut(&[f32; 18], &mut [f32; 18]),
    ) -> Result<()> {
        let mut frame_data = FrameData::default();
        self.read_packet(buf, header, out[0], &mut frame_data)?;

        for gr in 0..header.n_granules() {
            let granule = &mut frame_data.granules[gr];

            // Requantize all non-zero (big_values and count1 partition) spectral samples.
            requantize::requantize(header, &granule.channels[0], self.samples[gr][0]);

            // If there is a second channel...
            if header.channel_mode != ChannelMode::Mono {
                // Requantize all non-zero spectral samples in the second channel.
                requantize::requantize(header, &granule.channels[1], self.samples[gr][1]);

                // Apply joint stereo processing if it is used.
                stereo::stereo(header, granule, &mut self.samples[gr]);
            }

            for (ch, plane) in out.iter_mut().enumerate() {
                // Synthesis initializes all 576 PCM samples later. Until
                // then this granule's output can hold the interleaved
                // short windows without touching earlier PCM or overlap.
                let pcm = &mut plane[gr * 576..(gr + 1) * 576];
                let samples = &mut *self.samples[gr][ch];
                hybrid_synthesis::reorder(header, &mut granule.channels[ch], samples, pcm);

                // Apply the anti-aliasing filter to all block types other than short.
                hybrid_synthesis::antialias(&mut granule.channels[ch], samples);

                // Perform hybrid-synthesis (IMDCT and windowing). After this step, rzero is invalid
                // due to the overlap-add operation.
                hybrid_synthesis::hybrid_synthesis(
                    &granule.channels[ch],
                    &mut self.state.overlap[ch],
                    samples,
                    &mut dct4,
                );

                // Invert every second sample in every second sub-band to negate the frequency
                // inversion of the polyphase filterbank.
                hybrid_synthesis::frequency_inversion(samples);

                // Perform polyphase synthesis and generate PCM samples.
                synthesis::synthesis(&mut self.state.synthesis[ch], samples, pcm);
            }
        }

        Ok(())
    }
}
