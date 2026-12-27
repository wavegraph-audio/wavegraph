// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![allow(
    clippy::needless_range_loop,
    clippy::identity_op,
    clippy::excessive_precision,
    reason = "Keep the indexed butterfly terms, including zero offsets, and the reference transform coefficients together."
)]
#![cfg_attr(
    test,
    allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "The reference transforms use small, exact indices and round their binary64 sums to binary32."
    )
)]

use wavegraph_fft::dct::fixed::dct4_6;

use super::tables::{ANTIALIAS_CS_CA, IMDCT_WINDOWS};
use super::{GranuleChannel, common::*};
use crate::common::FrameHeader;

/// Reorder samples that are part of short blocks into sub-band order.
pub(super) fn reorder(
    header: &FrameHeader,
    channel: &mut GranuleChannel,
    buf: &mut [f32; 576],
    reorder_buf: &mut [f32],
) {
    // Only short blocks are reordered.
    if let BlockType::Short { is_mixed } = channel.block_type {
        // Every short block is split into 3 equally sized windows as illustrated below (e.g. for
        // a short scale factor band with win_len=4):
        //
        //    <- Window #1 ->  <- Window #2 ->  <- Window #3 ->
        //   [ 0 | 1 | 2 | 3 ][ 4 | 5 | 6 | 7 ][ 8 | 9 | a | b ]
        //    <-----  3 * Short Scale Factor Band Width  ----->
        //
        // Reordering interleaves the samples of each window as follows:
        //
        //   [ 0 | 4 | 8 | 1 | 5 | 9 | 2 | 6 | a | 3 | 7 | b ]
        //    <----  3 * Short Scale Factor Band Width  ---->
        //
        // Basically, reordering interleaves the 3 windows the same way that 3 planar audio buffers
        // would be interleaved.
        debug_assert!(channel.rzero <= 576);

        // In mixed blocks, only the short bands can be re-ordered. Determine the applicable bands.
        let bands = if is_mixed {
            let switch = SFB_MIXED_SWITCH_POINT[header.sample_rate_idx];
            &SFB_MIXED_BANDS[header.sample_rate_idx][switch..]
        } else {
            &SFB_SHORT_BANDS[header.sample_rate_idx]
        };

        let start = usize::from(bands[0]);
        let mut i = start;

        for [s0, s1, s2, s3] in short_windows(bands) {
            // Do not reorder short blocks that begin after the rzero partition boundary since
            // they're zeroed.
            if s0 >= channel.rzero {
                break;
            }

            // The three short sample windows.
            let win0 = &buf[s0..s1];
            let win1 = &buf[s1..s2];
            let win2 = &buf[s2..s3];

            // Interleave the three short sample windows.
            for ((w0, w1), w2) in win0.iter().zip(win1).zip(win2) {
                reorder_buf[i + 0] = *w0;
                reorder_buf[i + 1] = *w1;
                reorder_buf[i + 2] = *w2;
                i += 3;
            }
        }

        // Only this interval was written. The long prefix of a mixed
        // block and the all-zero suffix stay in the original spectrum.
        buf[start..i].copy_from_slice(&reorder_buf[start..i]);

        // After reordering, the start of the rzero partition may no longer be valid. Update it.
        channel.rzero = channel.rzero.max(i);
    }
}

/// Applies the anti-aliasing filter to sub-bands that are not part of short blocks.
pub(super) fn antialias(channel: &mut GranuleChannel, samples: &mut [f32; 576]) {
    if channel.rzero == 0 {
        return;
    }

    // The maximum number of sub-bands to anti-alias depends on block type.
    let sb_limit = match channel.block_type {
        // Short blocks are never anti-aliased.
        BlockType::Short { is_mixed: false } => return,
        // Mixed blocks have a long block span the first 36 samples (2 sub-bands). Therefore, only
        // anti-alias these two sub-bands.
        BlockType::Short { is_mixed: true } => 2,
        // All other block types allow anti-aliasing across all 32 sub-bands.
        _ => 32,
    };

    // Amortize the lazy initializer fetch over the entire anti-aliasing operation.
    let (cs, ca): &([f32; 8], [f32; 8]) = &ANTIALIAS_CS_CA;

    // The number of potentially non-zero sub-bands. All sub-bands from this index onwards are
    // zeroed.
    let sb_rzero = channel.rzero.div_ceil(18);

    // The anti-aliasing filter must be applied up-to the last non-zero long sub-band. After
    // anti-aliasing, the first zeroed sub-band may have non-zero values "smeared" into it.
    let antialias_end = 18 * sb_limit.min(sb_rzero + 1);

    // Extend rzero to cover possible smearing without discarding non-zero short sub-bands
    // beyond the first two long sub-bands of a mixed block.
    channel.rzero = channel.rzero.max(antialias_end);

    // Anti-aliasing is performed using 8 butterfly calculations at the boundaries of ADJACENT
    // sub-bands. For each calculation, there are two samples: lower and upper. For each iteration,
    // the lower sample index advances backwards from the boundary, while the upper sample index
    // advances forward from the boundary.
    //
    // For example, let B(li, ui) represent the butterfly calculation where li and ui are the
    // indices of the lower and upper samples respectively. If j is the index of the first sample
    // of a sub-band, then the iterations are as follows:
    //
    // B(j-1,j), B(j-2,j+1), B(j-3,j+2), B(j-4,j+3), B(j-5,j+4), B(j-6,j+5), B(j-7,j+6), B(j-8,j+7)
    //
    // The butterfly calculation itself can be illustrated as follows:
    //
    //              * cs[i]
    //   l0 -------o------(-)------> l1
    //               \    /                  l1 = l0 * cs[i] - u0 * ca[i]
    //                \  / * ca[i]           u1 = u0 * cs[i] + l0 * ca[i]
    //                 \
    //               /  \  * ca[i]           where:
    //             /     \                       cs[i], ca[i] are constant values for iteration i,
    //   u0 ------o------(+)-------> u1          derived from table B.9 of ISO/IEC 11172-3.
    //             * cs[i]
    //
    // Note that all butterfly calculations only involve two samples, and all iterations are
    // independent of each other. This lends itself well for SIMD processing.
    for sb in (18..antialias_end).step_by(18) {
        for i in 0..8 {
            let li = sb - 1 - i;
            let ui = sb + i;
            let lower = samples[li];
            let upper = samples[ui];
            samples[li] = lower * cs[i] - upper * ca[i];
            samples[ui] = upper * cs[i] + lower * ca[i];
        }
    }
}

/// The next granule needs 18 overlap samples per subband, but only nine
/// independent values. Apply the previous window when expanding a mirror
/// so the saved values keep their original precision and sign.
#[derive(Clone, Copy)]
pub(super) enum Tail {
    Empty,
    Long { bins: [f32; 9], start: bool },
    Short([f32; 9]),
}

impl Tail {
    /// Recover the windowed second half in the consumed spectrum.
    /// See ISO/IEC 11172-3, section 2.4.3.4, hybrid synthesis.
    fn write(&self, out: &mut [f32; 18]) {
        match self {
            Self::Empty => out.fill(0.0),
            Self::Long { bins, start } => {
                // A long or end block has the normal falling window.
                // A start block uses a short taper after a flat section.
                // Both multiply the same reflected DCT-IV pairs.
                let window = &IMDCT_WINDOWS[usize::from(*start)];
                for i in 0..9 {
                    out[i] = bins[i] * window[18 + i];
                    out[17 - i] = bins[i] * window[35 - i];
                }
            }
            Self::Short(samples) => {
                // The first six samples already combine two windows.
                // Only the third window reaches samples 6..12. Its last
                // three bins reflect into six samples, accumulated from
                // positive zero as in the full overlap buffer.
                out[..6].copy_from_slice(&samples[..6]);
                let window = &IMDCT_WINDOWS[2];
                for i in 6..9 {
                    out[i] = 0.0 + samples[i] * window[i];
                    out[17 - i] = 0.0 + samples[i] * window[17 - i];
                }
                out[12..].fill(0.0);
            }
        }
    }
}

/// Performs hybrid synthesis (IMDCT and windowing).
pub(super) fn hybrid_synthesis(
    channel: &GranuleChannel,
    overlap: &mut [Tail; 32],
    samples: &mut [f32; 576],
    dct4: &mut impl FnMut(&[f32; 18], &mut [f32; 18]),
) {
    // Each subband has 18 frequency lines and one folded tail.
    // A partially populated band still needs a complete transform.
    let (bands, _) = samples.as_chunks_mut::<18>();
    let mut pairs = bands.iter_mut().zip(overlap);
    let active = channel.rzero.div_ceil(18);

    // Mixed blocks use long windows only in the first two subbands.
    // Start and end blocks use the long transform with a transition window.
    let long = match channel.block_type {
        BlockType::Short { is_mixed: false } => 0,
        BlockType::Short { is_mixed: true } => active.min(2),
        _ => active,
    };
    for (band, history) in pairs.by_ref().take(long) {
        imdct36::imdct36(band, &channel.block_type, history, &mut *dct4);
    }

    // Each remaining active band contains three six-line short windows.
    for (band, history) in pairs.by_ref().take(active - long) {
        imdct12_win(band, history);
    }

    // Silent bands contribute only the previous granule's saved tail.
    for (band, history) in pairs {
        history.write(band);
        *history = Tail::Empty;
    }
}

/// Performs the 12-point IMDCT, and windowing for each of the 3 short windows of a short block, and
/// then overlap-adds the result.
fn imdct12_win(x: &mut [f32; 18], overlap: &mut Tail) {
    let window = &IMDCT_WINDOWS[2];
    let mut tmp = [0.0; 24];
    let mut next = [0.0; 9];

    // Three spectra share a subband. The six bins for window w
    // occupy every third line starting at w (ISO/IEC 11172-3,
    // section 2.4.3.4). Each window advances by six samples.
    for w in 0..3 {
        let spectrum = core::array::from_fn(|k| x[3 * k + w]);
        let mut bins = [0.0; 6];
        dct4_6(&spectrum, &mut bins);

        // The IMDCT shifts the DCT-IV by three samples. Reflect
        // the upper three bins around sample 3 with a sign change
        // and the lower three around sample 9 with the same sign.
        // The first and last six positions receive no contribution.
        let start = 6 + 6 * w;
        for i in 0..3 {
            let head = bins[3 + i];
            let tail = -bins[2 - i];
            tmp[start + i] += head * window[i];
            tmp[start + 5 - i] -= head * window[5 - i];
            if w == 2 {
                // At position 24 the second window has ended. Save
                // this last falling half before reflection and tapering.
                next[6 + i] = tail;
            } else {
                tmp[start + 6 + i] += tail * window[6 + i];
                tmp[start + 11 - i] += tail * window[11 - i];
            }
        }
    }

    // All input bins have been read, so the old delay can expand into x.
    overlap.write(x);
    for i in 0..18 {
        x[i] += tmp[i];
    }
    next[..6].copy_from_slice(&tmp[18..]);
    *overlap = Tail::Short(next);
}

/// Inverts odd samples in odd sub-bands.
pub fn frequency_inversion(samples: &mut [f32; 576]) {
    // There are 32 sub-bands spanning 576 samples:
    //
    //        0    18    36    54    72    90   108       558    576
    //        +-----+-----+-----+-----+-----+-----+ . . . . +------+
    // s[i] = | sb0 | sb1 | sb2 | sb3 | sb4 | sb5 | . . . . | sb31 |
    //        +-----+-----+-----+-----+-----+-----+ . . . . +------+
    //
    // The odd sub-bands are thusly:
    //
    //      sb1  -> s[ 18.. 36]
    //      sb3  -> s[ 54.. 72]
    //      sb5  -> s[ 90..108]
    //      ...
    //      sb31 -> s[558..576]
    //
    // Each odd sample in the aforementioned sub-bands must be negated.
    for i in (18..576).step_by(36) {
        // Sample negation is unrolled into a 2x4 + 1 (9) operation to improve vectorization.
        for j in (i..i + 16).step_by(8) {
            samples[j + 1] = -samples[j + 1];
            samples[j + 3] = -samples[j + 3];
            samples[j + 5] = -samples[j + 5];
            samples[j + 7] = -samples[j + 7];
        }
        samples[i + 18 - 1] = -samples[i + 18 - 1];
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use self::std::format;
    use super::{BlockType, GranuleChannel, IMDCT_WINDOWS, Tail, antialias, imdct12_win};
    use core::f64;

    #[test]
    fn folded_overlap_matches_full_granules() {
        use wavegraph_fft::dct::fixed::{dct4_6, dct4_18};

        assert!(size_of::<Tail>() <= 40);
        let mut folded = [Tail::Empty; 32];
        let mut previous = [[0.0f32; 18]; 32];
        for (block_type, active) in [
            (BlockType::Long, 32),
            (BlockType::Start, 27),
            (BlockType::Short { is_mixed: true }, 30),
            (BlockType::Short { is_mixed: false }, 3),
            (BlockType::End, 32),
            (BlockType::Long, 0),
            (BlockType::Long, 0),
        ] {
            let channel = GranuleChannel {
                block_type,
                rzero: active * 18,
                ..Default::default()
            };
            let mut samples = [0.0; 576];
            for (i, x) in samples[..channel.rzero].iter_mut().enumerate() {
                *x = f32::from(u8::try_from((i * 37 + active) % 71).expect("reduced modulo 71"))
                    - 35.0;
            }
            let input = samples;
            super::hybrid_synthesis(&channel, &mut folded, &mut samples, &mut dct4_18);

            // Materialize all 36 positions before adding the prior 18.
            // Check exact results across mixed and changing block types,
            // including bands whose last contribution drains into silence.
            for (sb, history) in previous.iter_mut().enumerate() {
                let out = &samples[18 * sb..18 * (sb + 1)];
                if sb >= active {
                    for i in 0..18 {
                        assert_eq!(out[i].to_bits(), history[i].to_bits());
                    }
                    history.fill(0.0);
                    continue;
                }
                let bins = &input.as_chunks::<18>().0[sb];
                let mut full = [0.0; 36];
                match channel.block_type {
                    BlockType::Short { is_mixed } if !is_mixed || sb >= 2 => {
                        for w in 0..3 {
                            let mut dct = [0.0; 6];
                            dct4_6(&core::array::from_fn(|i| bins[3 * i + w]), &mut dct);
                            let [a, b, c, d, e, f] = dct;
                            let raw = [d, e, f, -f, -e, -d, -c, -b, -a, -a, -b, -c];
                            for i in 0..12 {
                                full[6 + 6 * w + i] += raw[i] * IMDCT_WINDOWS[2][i];
                            }
                        }
                    }
                    _ => {
                        let mut dct = [0.0; 18];
                        dct4_18(bins, &mut dct);
                        let window = match channel.block_type {
                            BlockType::Start => &IMDCT_WINDOWS[1],
                            BlockType::End => &IMDCT_WINDOWS[3],
                            _ => &IMDCT_WINDOWS[0],
                        };
                        for i in 0..36 {
                            let value = match i {
                                0..9 => dct[9 + i],
                                9..27 => -dct[26 - i],
                                _ => -dct[i - 27],
                            };
                            full[i] = value * window[i];
                        }
                    }
                }
                for i in 0..18 {
                    let expected = history[i] + full[i];
                    assert_eq!(
                        out[i].to_bits(),
                        expected.to_bits(),
                        "band {sb}, sample {i}"
                    );
                    history[i] = full[18 + i];
                }
            }
        }
    }

    fn antialias_inputs(rzero: usize) -> [(&'static str, [f32; 576]); 3] {
        let mut signed = [0.0; 576];
        for (i, sample) in signed[..rzero].iter_mut().enumerate() {
            *sample = ((37 * i + 11) % 101) as f32 / 50.0 - 1.0;
        }
        let mut impulse = [0.0; 576];
        if rzero > 0 {
            impulse[rzero - 1] = if rzero.is_multiple_of(2) { -1.0 } else { 1.0 };
        }

        [
            ("signed", signed),
            ("impulse", impulse),
            ("zero", [0.0; 576]),
        ]
    }

    #[test]
    fn reorder_uses_only_the_windows_written_to_pcm() {
        let header = super::FrameHeader::parse([0xff, 0xfb, 0x90, 0]).expect("44.1 kHz");
        for (is_mixed, start) in [(false, 0), (true, 36)] {
            // At 44.1 kHz the first short band in either layout has
            // four lines per window. Its last line is already zero.
            let mut channel = GranuleChannel {
                block_type: BlockType::Short { is_mixed },
                rzero: start + 11,
                ..GranuleChannel::default()
            };
            let mut samples = [0.0; 576];
            samples[..start].fill(-1.0);
            for (i, sample) in samples[start..channel.rzero].iter_mut().enumerate() {
                *sample = (i + 1) as f32;
            }
            let mut pcm = [f32::NAN; 576];
            super::reorder(&header, &mut channel, &mut samples, &mut pcm);
            assert_eq!(channel.rzero, start + 12);
            assert_eq!(
                &samples[start..start + 12],
                &[1., 5., 9., 2., 6., 10., 3., 7., 11., 4., 8., 0.]
            );
            assert!(samples[..start].iter().all(|&x| x == -1.0));
            assert!(samples[start + 12..].iter().all(|&x| x == 0.0));
        }
    }

    #[test]
    fn antialias_bounds() {
        for rzero in 0..=576 {
            for (pattern, samples) in antialias_inputs(rzero) {
                for block_type in [
                    BlockType::Long,
                    BlockType::Start,
                    BlockType::End,
                    BlockType::Short { is_mixed: false },
                    BlockType::Short { is_mixed: true },
                ] {
                    let context =
                        format!("block_type={block_type:?}, rzero={rzero}, input={pattern}");
                    let mut channel = GranuleChannel {
                        block_type,
                        rzero,
                        ..Default::default()
                    };
                    let mut actual = samples;
                    antialias(&mut channel, &mut actual);

                    assert!(
                        (rzero..=576).contains(&channel.rzero),
                        "{context}: invalid output rzero {}",
                        channel.rzero
                    );
                    assert!(
                        actual[channel.rzero..].iter().all(|&sample| sample == 0.0),
                        "{context}: non-zero samples beyond rzero"
                    );

                    if rzero == 0 {
                        assert_eq!(channel.rzero, 0, "{context}");
                    } else {
                        // A butterfly can extend the potentially non-zero prefix by at most
                        // one sub-band.
                        let input_bands = rzero.div_ceil(18);
                        let output_bands = channel.rzero.div_ceil(18);
                        assert!(
                            output_bands <= input_bands + 1,
                            "{context}: excessive rzero"
                        );
                    }
                }
            }
        }
    }

    // Only long sub-bands should be anti-aliased.
    #[test]
    fn antialias_short_bands() {
        for rzero in 0..=576 {
            for (pattern, samples) in antialias_inputs(rzero) {
                for is_mixed in [false, true] {
                    let block_type = BlockType::Short { is_mixed };
                    let context =
                        format!("block_type={block_type:?}, rzero={rzero}, input={pattern}");
                    let mut channel = GranuleChannel {
                        block_type,
                        rzero,
                        ..Default::default()
                    };
                    let mut actual = samples;
                    antialias(&mut channel, &mut actual);

                    if is_mixed {
                        assert_eq!(&actual[36..], &samples[36..], "{context}");
                    } else {
                        assert_eq!(actual, samples, "{context}");
                        assert_eq!(channel.rzero, rzero, "{context}");
                    }
                }
            }
        }
    }

    // An impulse must smear non-zero values into the next zeroed sub-band.
    #[test]
    fn antialias_long_boundaries() {
        for boundary in [18, 36, 558] {
            for block_type in [BlockType::Long, BlockType::Start, BlockType::End] {
                let context = format!("block_type={block_type:?}, boundary={boundary}");
                let mut channel = GranuleChannel {
                    block_type,
                    rzero: boundary,
                    ..Default::default()
                };

                let mut actual = [0.0; 576];
                actual[boundary - 1] = 1.0;

                antialias(&mut channel, &mut actual);

                // For the first butterfly coefficient, c = -0.6:
                // cs = 1 / sqrt(1 + c*c), ca = c * cs.
                let mut expected = [0.0; 576];
                expected[boundary - 1] = 0.857_492_9;
                expected[boundary] = -0.514_495_8;

                for (i, (&actual, &expected)) in actual.iter().zip(&expected).enumerate() {
                    assert!(
                        (actual - expected).abs() < 1e-6,
                        "{context}: sample {i}: expected {expected}, got {actual}"
                    );
                }
            }
        }
    }

    #[test]
    fn antialias_mixed_block() {
        let mut channel = GranuleChannel {
            block_type: BlockType::Short { is_mixed: true },
            rzero: 54,
            ..Default::default()
        };

        let mut actual = [0.0; 576];
        actual[17] = 1.0; // Boundary between the two long sub-bands.
        actual[35] = 1.0; // Boundary between long and short sub-bands.
        actual[53] = 1.0; // Non-zero short-band content.

        // Only the boundary between the two long sub-bands is anti-aliased.
        // For c = -0.6: cs = 1 / sqrt(1 + c*c), ca = c * cs.
        let mut expected = actual;
        expected[17] = 0.857_492_9;
        expected[18] = -0.514_495_8;

        antialias(&mut channel, &mut actual);

        assert_eq!(channel.rzero, 54);

        for (i, (&actual, &expected)) in actual.iter().zip(&expected).enumerate() {
            assert!(
                (actual - expected).abs() < 1e-6,
                "sample {i}: expected {expected}, got {actual}"
            );
        }
    }

    fn imdct12_analytical(x: &[f32; 6]) -> [f32; 12] {
        const PI_24: f64 = f64::consts::PI / 24.0;

        let mut result = [0f32; 12];

        for i in 0..12 {
            let mut sum = 0.0;
            for k in 0..6 {
                sum +=
                    f64::from(x[k]) * (PI_24 * ((2 * i + (12 / 2) + 1) * (2 * k + 1)) as f64).cos();
            }
            result[i] = sum as f32;
        }

        result
    }

    #[test]
    fn verify_imdct12_win() {
        const TEST_VECTOR: [f32; 18] = [
            0.0976, 0.9321, 0.6138, 0.0857, 0.0433, 0.4855, 0.2144, 0.8488, //
            0.6889, 0.2983, 0.1957, 0.7037, 0.0052, 0.0197, 0.3188, 0.5123, //
            0.2994, 0.7157,
        ];

        let window = &IMDCT_WINDOWS[2];

        let mut actual = TEST_VECTOR;
        let mut history = Tail::Empty;
        imdct12_win(&mut actual, &mut history);
        let mut overlap = [0.0; 18];
        history.write(&mut overlap);

        // The following block performs 3 analytical 12-point IMDCTs over the test vector, and then
        // windows and overlaps the results to generate the final result.
        let expected = {
            let mut expected = [0f32; 36];

            let mut x0 = [0f32; 6];
            let mut x1 = [0f32; 6];
            let mut x2 = [0f32; 6];

            for i in 0..6 {
                x0[i] = TEST_VECTOR[3 * i + 0];
                x1[i] = TEST_VECTOR[3 * i + 1];
                x2[i] = TEST_VECTOR[3 * i + 2];
            }

            let imdct0 = imdct12_analytical(&x0);
            let imdct1 = imdct12_analytical(&x1);
            let imdct2 = imdct12_analytical(&x2);

            for i in 0..12 {
                expected[6 + i] += imdct0[i] * window[i];
                expected[12 + i] += imdct1[i] * window[i];
                expected[18 + i] += imdct2[i] * window[i];
            }

            expected
        };

        for i in 0..18 {
            assert!((expected[i] - actual[i]).abs() < 0.00001);
            assert!((expected[i + 18] - overlap[i]).abs() < 0.00001);
        }
    }
}

mod imdct36 {
    use super::{BlockType, IMDCT_WINDOWS, Tail};

    /// Performs an Inverse Modified Discrete Cosine Transform (IMDCT) transforming 18
    /// frequency-domain input samples, into 36 time-domain output samples.
    ///
    /// Both kernels use Szu-Wei Lee's mapping from the DCT-IV to the IMDCT
    /// [1]. The default also uses Lee's scaled cosine transforms.
    ///
    /// [1] Szu-Wei Lee, "Improved algorithm for efficient computation of the forward and backward
    /// MDCT in MPEG audio coder", IEEE Transactions on Circuits and Systems II: Analog and Digital
    /// Signal Processing, vol. 48, no. 10, pp. 990-994, 2001.
    ///
    /// https://ieeexplore.ieee.org/document/974789
    pub(super) fn imdct36(
        x: &mut [f32; 18],
        block: &BlockType,
        overlap: &mut Tail,
        dct_iv: impl FnOnce(&[f32; 18], &mut [f32; 18]),
    ) {
        let mut dct = [0f32; 18];

        dct_iv(x, &mut dct);
        overlap.write(x);

        // Lee's mapping reflects each DCT bin into two IMDCT positions.
        // For i = 0..=8, bin 9+i appears at i and, negated, at 17-i.
        // Only the end window changes the rising half. Mixed blocks
        // use the normal long window in the first two subbands.
        let window = match block {
            BlockType::End => &IMDCT_WINDOWS[3],
            _ => &IMDCT_WINDOWS[0],
        };
        for i in 0..9 {
            let j = 17 - i;
            let head = dct[9 + i];
            x[i] += head * window[i];
            x[j] -= head * window[j];
        }

        // Bin 8-i appears negated at both 18+i and 35-i. Store it
        // once, with the choice of falling window for the next call.
        *overlap = Tail::Long {
            bins: core::array::from_fn(|i| -dct[8 - i]),
            start: matches!(block, BlockType::Start),
        };
    }

    #[cfg(test)]
    mod tests {
        use super::{BlockType, IMDCT_WINDOWS, Tail, imdct36};
        use core::f64;

        fn imdct36_analytical(x: &[f32; 18]) -> [f32; 36] {
            let mut result = [0f32; 36];

            const PI_72: f64 = f64::consts::PI / 72.0;

            for i in 0..36 {
                let mut sum = 0.0;
                for j in 0..18 {
                    sum += f64::from(x[j])
                        * (PI_72 * (((2 * i) + 1 + 18) * ((2 * j) + 1)) as f64).cos();
                }
                result[i] = sum as f32;
            }
            result
        }

        #[test]
        fn long_windows_preserve_overlap() {
            check_windows(wavegraph_fft::dct::fixed::dct4_18);
            #[cfg(feature = "fft-dct")]
            check_windows(crate::fft_dct4);
        }

        fn check_windows(dct4: fn(&[f32; 18], &mut [f32; 18])) {
            // Each impulse gives one column of the 36 x 18 IMDCT matrix.
            // Compare the windowed sum with a direct cosine evaluation,
            // carrying the second half to the next call independently.
            for (kind, index) in [
                (BlockType::Long, 0),
                (BlockType::Start, 1),
                (BlockType::End, 3),
            ] {
                let window = &IMDCT_WINDOWS[index];
                let mut history = Tail::Empty;
                let mut overlap = [0.0; 18];
                let mut expected_tail = [0.0; 18];
                for impulse in 0..=18 {
                    // A final silent block emits the last tail and clears it.
                    let mut block = [0.0; 18];
                    if impulse < 18 {
                        block[impulse] = 1.0;
                    }
                    let reference = imdct36_analytical(&block);
                    imdct36(&mut block, &kind, &mut history, dct4);
                    history.write(&mut overlap);

                    for i in 0..18 {
                        let expected = expected_tail[i] + reference[i] * window[i];
                        expected_tail[i] = reference[i + 18] * window[i + 18];
                        assert!((block[i] - expected).abs() < 1e-5);
                        assert!((overlap[i] - expected_tail[i]).abs() < 1e-5);
                    }
                }
                assert_eq!(overlap, [0.0; 18]);
            }
        }

        #[test]
        fn verify_imdct36() {
            check_imdct36(wavegraph_fft::dct::fixed::dct4_18);
            #[cfg(feature = "fft-dct")]
            check_imdct36(crate::fft_dct4);
        }

        fn check_imdct36(dct4: fn(&[f32; 18], &mut [f32; 18])) {
            const TEST_VECTOR: [f32; 18] = [
                0.0976, 0.9321, 0.6138, 0.0857, 0.0433, 0.4855, 0.2144, 0.8488, //
                0.6889, 0.2983, 0.1957, 0.7037, 0.0052, 0.0197, 0.3188, 0.5123, //
                0.2994, 0.7157,
            ];

            let mut actual = TEST_VECTOR;
            let mut history = Tail::Empty;
            let mut overlap = [0.0; 18];
            imdct36(&mut actual, &BlockType::Long, &mut history, dct4);
            history.write(&mut overlap);

            let expected = imdct36_analytical(&TEST_VECTOR);
            let window = &IMDCT_WINDOWS[0];

            for i in 0..18 {
                assert!((expected[i] * window[i] - actual[i]).abs() < 0.00001);
                assert!((expected[i + 18] * window[i + 18] - overlap[i]).abs() < 0.00001);
            }
        }
    }
}
