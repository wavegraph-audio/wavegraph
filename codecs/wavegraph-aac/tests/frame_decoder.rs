// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Compare decoded AAC-LC against independently decoded FFmpeg samples.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "ADTS fixture lengths fit 13 bits. Amplitudes use normalized f32 samples."
)]

use wavegraph_aac::AacFrameDecoder;
use wavegraph_codec::{Error, Result};

const STEREO: &[u8] = include_bytes!("data/stereo.aac");
const MONO: &[u8] = include_bytes!("data/mono.aac");

// These fixtures each have one access unit per seven-byte ADTS header
// without a CRC. The 13-bit frame length includes the header itself.
fn next_unit<'a>(bytes: &mut &'a [u8]) -> &'a [u8] {
    let length = (usize::from(bytes[3] & 3) << 11)
        | (usize::from(bytes[4]) << 3)
        | usize::from(bytes[5] >> 5);
    let (unit, remaining) = bytes.split_at(length);
    *bytes = remaining;
    &unit[7..]
}

#[test]
fn stereo_and_audio_specific_config() -> Result<()> {
    // FFmpeg reference PCM: sample 313 of each frame and total energy per channel.
    const LEFT: &[(f32, f64)] = &[
        (-0.00040, 0.00019),
        (0.08732, 9.74399),
        (0.10630, 7.95174),
        (-0.04989, 7.50642),
        (-0.11683, 7.62182),
        (-0.00834, 2.39913),
    ];
    const RIGHT: &[(f32, f64)] = &[
        (-0.00271, 0.02774),
        (0.11314, 30.33960),
        (0.24646, 33.22960),
        (0.19065, 30.90804),
        (-0.02845, 29.59128),
        (-0.14940, 9.04678),
    ];
    // The container's AudioSpecificConfig overrides fallback metadata.
    let mut decoder = AacFrameDecoder::try_new(&[0x12, 0x10], 0, 0)?;
    assert_eq!(decoder.spec().rate, 44_100);
    assert_eq!(decoder.spec().channels, 2);
    assert_eq!(decoder.max_frames(), 1024);
    let mut pcm = [[0.0; 1025]; 2];
    for _ in 0..2 {
        let mut stream = STEREO;
        for (i, (&left, &right)) in LEFT.iter().zip(RIGHT).enumerate() {
            let packet = next_unit(&mut stream);
            let [l, r] = &mut pcm;
            assert!(matches!(
                decoder.decode_into(packet, &mut [l, &mut r[..16]]),
                Err(Error::LimitError(_))
            ));
            assert_eq!(decoder.decode_into(packet, &mut [l, r])?, 1024);
            for (plane, (sample, energy)) in pcm.iter().zip([left, right]) {
                assert!(
                    (plane[313] - sample).abs() < 0.0001,
                    "frame {i}: {} vs {sample}",
                    plane[313]
                );
                let sum: f64 = plane[..1024]
                    .iter()
                    .map(|&value| f64::from(value) * f64::from(value))
                    .sum();
                assert!((sum - energy).abs() < 0.01, "frame {i}: {sum} vs {energy}");
                assert_eq!(plane[1024], 0.0);
            }
        }
        assert!(stream.is_empty());
        decoder.reset();
    }
    Ok(())
}

#[test]
fn stereo_noise_correlation() -> Result<()> {
    // A common long window with one noise band, equal gains, and no
    // other tools. The two explicit masks differ only in ms_used[0].
    let mut packet = [
        0x21, 0x00, 0x4a, 0xab, 0x43, 0x00, 0x15, 0x5a, 0x18, 0x00, 0xe0,
    ];
    let mut decoder = AacFrameDecoder::from_adts(44_100, 2)?;
    let mut left = [0.0; 1024];
    let mut right = [0.0; 1024];
    decoder.decode_into(&packet, &mut [&mut left, &mut right])?;
    assert_ne!(left, right);

    // Start with the same noise seed and no overlap. The mask should
    // change only the right channel, making both planes identical.
    let reference = left;
    assert!(reference.iter().any(|&x| x != 0.0));
    packet[2] |= 0x04;
    decoder.reset();
    decoder.decode_into(&packet, &mut [&mut left, &mut right])?;
    assert_eq!(left, reference);
    assert_eq!(right, reference);
    Ok(())
}

#[test]
fn mono_from_adts_metadata_and_truncation() -> Result<()> {
    let mut decoder = AacFrameDecoder::try_new(&[], 48_000, 1)?;
    let mut pcm = [0.0; 1024];
    let mut stream = MONO;
    assert!(
        decoder
            .decode_into(&next_unit(&mut stream)[..5], &mut [&mut pcm])
            .is_err()
    );
    let mut stream = MONO;
    for sample in [-0.00008, -0.24981, -0.02690, 0.25488, 0.07285] {
        let packet = next_unit(&mut stream);
        assert_eq!(decoder.decode_into(packet, &mut [&mut pcm])?, 1024);
        assert!((pcm[313] - sample).abs() < 0.0001);
    }
    assert!(stream.is_empty());
    Ok(())
}

#[test]
fn rejects_invalid_configuration_and_unsupported_profiles() {
    assert!(AacFrameDecoder::try_new(&[], 48_000, 0).is_err());
    assert!(AacFrameDecoder::try_new(&[], 0, 2).is_err());
    assert!(AacFrameDecoder::try_new(&[0x12], 0, 0).is_err());
    assert!(AacFrameDecoder::try_new(&[0x12, 0x14], 0, 0).is_err());
    assert!(AacFrameDecoder::try_new(&[0x12, 0x10, 0x56, 0xe5, 0x80], 0, 0).is_err());
    assert!(AacFrameDecoder::try_new(&[0x2a, 0x10], 0, 0).is_err());
}

#[test]
fn failed_second_channel_discards_both_histories() -> Result<()> {
    // Decode a long start, then fail on the first right transform of
    // the short frame. The left channel has already saved its overlap.
    let mut stream = STEREO;
    let first = next_unit(&mut stream);
    let short = next_unit(&mut stream);
    let mut decoder = AacFrameDecoder::from_adts(44_100, 2)?;
    let mut reference = [[0.0; 1024]; 2];
    let [l, r] = &mut reference;
    decoder.decode_into(first, &mut [l, r])?;

    let mut pcm = [[0.0; 1024]; 2];
    let [l, r] = &mut pcm;
    let failure = Error::LimitError("injected FFT failure");
    let mut calls = 0;
    let result = decoder.decode_into_with_fft(short, &mut [l, r], |work| {
        assert_eq!(work.len(), 64);
        calls += 1;
        if calls == 9 {
            return Err(failure);
        }
        // Mark the completed left channel's delay with a nonzero DC bin.
        work.fill(Default::default());
        work[0].re = 1.0;
        Ok(())
    });
    assert_eq!(result, Err(failure));
    assert_eq!(calls, 9);

    // Replaying the first packet must give the exact fresh-decoder PCM
    // on both channels, with no explicit reset by the caller.
    let [l, r] = &mut pcm;
    decoder.decode_into(first, &mut [l, r])?;
    for (got, want) in pcm.as_flattened().iter().zip(reference.as_flattened()) {
        assert_eq!(got.to_bits(), want.to_bits());
    }
    Ok(())
}
