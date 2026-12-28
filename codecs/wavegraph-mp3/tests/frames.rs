// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Exercise the packet API and persistent filter and reservoir state.

use wavegraph_codec::{AudioSpec, Error, Result};
use wavegraph_mp3::{Mp3FrameDecoder, Mp3FrameInfo};

const LEN: usize = Mp3FrameDecoder::SCRATCH_LEN;

#[test]
fn native_formats_and_buffer_tails() -> Result<()> {
    // MPEG-1 uses 128 kbit/s. The lower-rate profiles use 64 kbit/s.
    // The empty side information requests silent spectra in every granule.
    for (version, fields, rate, bytes, frames) in [
        (0xfb, 0x90, 44_100, 417, 1152),
        (0xfb, 0x94, 48_000, 384, 1152),
        (0xfb, 0x98, 32_000, 576, 1152),
        (0xf3, 0x80, 22_050, 208, 576),
        (0xf3, 0x84, 24_000, 192, 576),
        (0xf3, 0x88, 16_000, 288, 576),
        (0xe3, 0x80, 11_025, 417, 576),
        (0xe3, 0x84, 12_000, 384, 576),
        (0xe3, 0x88, 8_000, 576, 576),
    ] {
        for (mode, channels) in [(0, 2), (0x60, 2), (0x80, 2), (0xc0, 1)] {
            let header = [0xff, version, fields, mode];
            let info = Mp3FrameInfo::parse(header)?;
            let spec = AudioSpec { rate, channels };
            assert_eq!(
                info,
                Mp3FrameInfo {
                    spec,
                    frames,
                    frame_len: bytes
                }
            );

            let mut packet = [0; 576];
            packet[..4].copy_from_slice(&header);
            let mut decoder = Mp3FrameDecoder::new();
            let mut scratch = [f32::NAN; LEN];
            let mut planes = [[2.0; 1153]; 2];
            let [left, right] = &mut planes;
            assert_eq!(
                decoder.decode_with_scratch(&packet[..bytes], &mut [left, right], &mut scratch)?,
                frames
            );
            assert_eq!(decoder.spec(), Some(spec));
            for plane in &planes[..channels] {
                assert!(plane[..frames].iter().all(|&v| v == 0.0));
                assert!(plane[frames..].iter().all(|&v| v == 2.0));
            }
            if channels == 1 {
                assert_eq!(planes[1], [2.0; 1153]);
            }
        }
    }
    Ok(())
}

#[test]
fn framing_and_signal_changes() -> Result<()> {
    for bad in [
        [0; 4],
        [0xff, 0xfd, 0x94, 0],
        [0xff, 0xff, 0x44, 0],
        [0xff, 0xeb, 0x94, 0],
        [0xff, 0xfb, 0x9c, 0],
        [0xff, 0xfb, 0xf4, 0],
    ] {
        assert!(Mp3FrameInfo::parse(bad).is_err());
    }
    assert!(matches!(
        Mp3FrameInfo::parse([0xff, 0xfb, 0, 0]),
        Err(Error::Unsupported(_))
    ));
    for version in [0xfb, 0xe3] {
        assert_eq!(
            Mp3FrameInfo::parse([0xff, version, 0xea, 0])?.frame_len,
            Mp3FrameInfo::MAX_FRAME_LEN
        );
    }

    let mut decoder = Mp3FrameDecoder::new();
    let mut scratch = [f32::NAN; LEN];
    let mut left = [2.0; 1152];
    let mut right = [2.0; 1152];
    let mut out = [&mut left[..], &mut right[..]];
    let mut packet = [0; 386];
    // MPEG-1 at 48 kHz, padding bit set, with a protection word before side information.
    packet[..6].copy_from_slice(&[0xff, 0xfa, 0x96, 0, 0xff, 0xff]);
    for len in [0, 3, 384, 386] {
        assert!(
            decoder
                .decode_with_scratch(&packet[..len], &mut out, &mut scratch)
                .is_err()
        );
        assert!(decoder.spec().is_none());
    }
    assert_eq!(
        decoder.decode_with_scratch(&packet[..385], &mut out, &mut scratch)?,
        1152
    );
    assert!(out.iter().flat_map(|p| p.iter()).all(|&s| s == 0.0));
    packet[3] = 0xc0;
    assert!(
        decoder
            .decode_with_scratch(&packet[..385], &mut out, &mut scratch)
            .is_err()
    );
    packet[..4].copy_from_slice(&[0xff, 0xf3, 0x84, 0]);
    assert!(
        decoder
            .decode_with_scratch(&packet[..192], &mut out, &mut scratch)
            .is_err()
    );
    Ok(())
}

fn dependent_packets() -> [[u8; 384]; 2] {
    let mut first = [0; 384];
    first[..4].copy_from_slice(&[0xff, 0xfb, 0x94, 0]);
    let mut second = first;
    // The second packet points one byte back into the first. Its first left granule
    // codes one pair (+1, 0) with Huffman table 1 and global gain 210.
    first[383] = 0x40;
    second[4..12].copy_from_slice(&[0, 0x80, 0, 3, 0, 0xe9, 0, 0x20]);
    [first, second]
}

#[test]
fn maximum_back_reference_spans_packets() -> Result<()> {
    let mut decoder = Mp3FrameDecoder::new();
    let mut scratch = [f32::NAN; LEN];
    let mut left = [f32::NAN; 1153];
    let mut right = [f32::NAN; 1153];

    // MPEG-1 stereo at 32 kHz. The middle packet carries 144 bytes
    // minus a four-byte header and 32 bytes of side information. It
    // references 511 bytes of history without consuming any of them.
    let mut middle = [0; 144];
    middle[..6].copy_from_slice(&[0xff, 0xfb, 0x18, 0, 0xff, 0x80]);
    let mut first = [0; Mp3FrameInfo::MAX_FRAME_LEN];
    first[..4].copy_from_slice(&[0xff, 0xfb, 0xea, 0]);
    first[Mp3FrameInfo::MAX_FRAME_LEN - (511 - 108)] = 0x40;

    // The last frame has both the maximum packet length and the
    // maximum back-reference. Its first pair now lies in frame one.
    let mut last = [0; Mp3FrameInfo::MAX_FRAME_LEN];
    last[..4].copy_from_slice(&first[..4]);
    last[4..12].copy_from_slice(&dependent_packets()[1][4..12]);
    last[4] = 0xff;
    for packet in [&first[..], &middle[..], &last[..]] {
        decoder.decode_with_scratch(packet, &mut [&mut left, &mut right], &mut scratch)?;
    }
    assert!(left[..1152].iter().all(|s| s.is_finite()));
    assert!(left[..1152].iter().any(|&s| s != 0.0));
    assert!(right[..1152].iter().all(|&s| s == 0.0));
    assert!(left[1152].is_nan() && right[1152].is_nan());

    // The first two frames are silent but the last reaches into the
    // first one. A failed scratch reservation must leave it intact.
    let mut fast = Mp3FrameDecoder::new();
    let mut work = [f32::NAN; Mp3FrameDecoder::PRIME_SCRATCH_LEN];
    fast.prime_with_scratch(&first, &mut work)?;
    assert_eq!(fast.spec(), decoder.spec());
    assert!(matches!(
        fast.prime_with_scratch(&middle, &mut work[..LEN]),
        Err(Error::LimitError(_))
    ));
    fast.prime_with_scratch(&middle, &mut work)?;
    let mut output = [[0.0; 1152]; 2];
    let [a, b] = &mut output;
    fast.decode_with_scratch(&last, &mut [a, b], &mut scratch)?;
    assert_eq!(&output[0][..], &left[..1152]);
    assert_eq!(&output[1][..], &right[..1152]);
    Ok(())
}

#[test]
fn one_full_mpeg1_packet_after_priming_restores_both_filters() -> Result<()> {
    let [first, second] = dependent_packets();
    let mut reference = Mp3FrameDecoder::new();
    let mut fast = Mp3FrameDecoder::new();
    let mut work = [0.0; Mp3FrameDecoder::PRIME_SCRATCH_LEN];
    let mut expected = [[0.0; 1152]; 2];
    let mut actual = expected;
    // Skip synthesis of a non-silent packet. Both paths must agree
    // after a complete warmup packet and on subsequent audible PCM.
    for packet in [&first, &second] {
        let [l, r] = &mut expected;
        reference.decode_with_scratch(packet, &mut [l, r], &mut work)?;
        fast.prime_with_scratch(packet, &mut work)?;
    }
    assert!(expected[0].iter().any(|&v| v != 0.0));
    for (i, packet) in [&first, &second, &first].into_iter().enumerate() {
        let [l, r] = &mut expected;
        reference.decode_with_scratch(packet, &mut [l, r], &mut work)?;
        let [l, r] = &mut actual;
        fast.decode_with_scratch(packet, &mut [l, r], &mut work)?;
        if i != 0 {
            assert_eq!(actual, expected);
        }
    }
    Ok(())
}

#[test]
fn shared_scratch_retry_and_reset() -> Result<()> {
    assert_eq!(LEN * size_of::<f32>(), 9216);
    let mut stream = Mp3FrameDecoder::new();
    let mut other = Mp3FrameDecoder::new();
    let mut planes = [[2.0; 4608]; 2];
    let [left, right] = &mut planes;
    let (left, scratch) = left.split_at_mut(1152);
    let mut out = [left, &mut right[..1152]];
    let [first, second] = dependent_packets();
    let mut silent = first;
    silent[383] = 0;

    for (i, packet) in [&first, &second, &first].into_iter().enumerate() {
        scratch[..LEN].fill(f32::NAN);
        if i == 1 {
            // Failed reservations must preserve the single-byte back-reference.
            let mut short = [2.0; 1151];
            for result in [
                stream.decode_with_scratch(packet, &mut out, &mut scratch[..LEN - 1]),
                stream.decode_with_scratch(packet, &mut out[..1], scratch),
                stream.decode_with_scratch(packet, &mut [out[0], &mut short], scratch),
                stream.decode_with_scratch(packet, &mut [&mut short, out[1]], scratch),
            ] {
                assert!(matches!(result, Err(Error::LimitError(_))));
            }
            assert_eq!(short, [2.0; 1151]);
            assert!(scratch[..LEN].iter().all(|s| s.is_nan()));
            assert!(out.iter().flat_map(|p| p.iter()).all(|&s| s == 0.0));
        }
        assert_eq!(stream.decode_with_scratch(packet, &mut out, scratch)?, 1152);
        if i == 1 {
            assert!(out[0].iter().any(|&v| v != 0.0));
            assert!(out[0].iter().all(|v| v.is_finite()));
            assert!(out[1].iter().all(|&v| v == 0.0));
        }
        // The other stream must neither acquire the first stream's history
        // nor substitute its own zero byte into the first stream's reservoir.
        other.decode_with_scratch(&silent, &mut out, scratch)?;
        assert!(out.iter().flat_map(|p| p.iter()).all(|&s| s == 0.0));
        assert!(scratch[LEN..].iter().all(|&s| s == 2.0));
    }
    let spec = stream.spec();
    stream.reset();
    assert_eq!(stream.spec(), spec);
    scratch[..LEN].fill(f32::NAN);
    stream.decode_with_scratch(&second, &mut out, scratch)?;
    assert!(out.iter().flat_map(|p| p.iter()).all(|&s| s == 0.0));
    Ok(())
}

#[test]
fn explicitly_selected_long_transform() -> Result<()> {
    let mut ordinary = Mp3FrameDecoder::new();
    let mut custom = Mp3FrameDecoder::new();
    let mut scratch = [0.; LEN];
    let mut invoked = false;
    for packet in dependent_packets() {
        let [mut l, mut r] = [[0.; 1152]; 2];
        let [mut a, mut b] = [[0.; 1152]; 2];
        ordinary.decode_with_scratch(&packet, &mut [&mut l, &mut r], &mut scratch)?;
        custom.decode_with_dct4(&packet, &mut [&mut a, &mut b], &mut scratch, |x, y| {
            invoked = true;
            wavegraph_fft::dct::fixed::dct4_18(x, y);
        })?;
        assert_eq!([l, r], [a, b]);
    }
    assert!(invoked);
    Ok(())
}

#[cfg(feature = "fft-dct")]
#[test]
fn fft_experiment_preserves_synthesis_gain() -> Result<()> {
    let mut ordinary = Mp3FrameDecoder::new();
    let mut alternate = Mp3FrameDecoder::new();
    let mut scratch = [0.; LEN];
    for packet in dependent_packets() {
        let mut actual = [[0.; 1152]; 2];
        let mut expected = [[0.; 1152]; 2];
        let [l, r] = &mut expected;
        let [a, b] = &mut actual;
        ordinary.decode_with_scratch(&packet, &mut [l, r], &mut scratch)?;
        alternate.decode_with_dct4(&packet, &mut [a, b], &mut scratch, wavegraph_mp3::fft_dct4)?;
        for (x, y) in actual.as_flattened().iter().zip(expected.as_flattened()) {
            assert!((x - y).abs() < 1e-5);
        }
    }
    Ok(())
}
