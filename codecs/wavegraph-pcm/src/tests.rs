// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::{PcmFormat::*, *};

const STEREO: AudioSpec = AudioSpec {
    rate: 44_100,
    channels: 2,
};

#[test]
fn integer_formats_keep_the_most_significant_bits() -> Result<()> {
    // The high word is 0x8035 on the left and 0x7fff on the right. Set
    // discarded bytes near the upper limit to expose accidental rounding.
    let signed = [-32_715, i16::MAX];
    let unsigned = [53, -1];
    for (format, data, expected) in [
        (S8, &[0x80, 0x7f][..], [i16::MIN, 32_512]),
        (U8, &[0x80, 0x7f], [0, -256]),
        (S16Le, &[0x35, 0x80, 0xff, 0x7f], signed),
        (S16Be, &[0x80, 0x35, 0x7f, 0xff], signed),
        (U16Le, &[0x35, 0x80, 0xff, 0x7f], unsigned),
        (U16Be, &[0x80, 0x35, 0x7f, 0xff], unsigned),
        (S24Le, &[0xff, 0x35, 0x80, 0xfe, 0xff, 0x7f], signed),
        (S24Be, &[0x80, 0x35, 0xff, 0x7f, 0xff, 0xfe], signed),
        (U24Le, &[0xff, 0x35, 0x80, 0xfe, 0xff, 0x7f], unsigned),
        (U24Be, &[0x80, 0x35, 0xff, 0x7f, 0xff, 0xfe], unsigned),
        (
            S32Le,
            &[0xfe, 0xff, 0x35, 0x80, 0xff, 0xfe, 0xff, 0x7f],
            signed,
        ),
        (
            S32Be,
            &[0x80, 0x35, 0xff, 0xfe, 0x7f, 0xff, 0xfe, 0xff],
            signed,
        ),
        (
            U32Le,
            &[0xfe, 0xff, 0x35, 0x80, 0xff, 0xfe, 0xff, 0x7f],
            unsigned,
        ),
        (
            U32Be,
            &[0x80, 0x35, 0xff, 0xfe, 0x7f, 0xff, 0xfe, 0xff],
            unsigned,
        ),
    ] {
        let mut decoder = PcmFrameDecoder::try_new(format, STEREO, None)?;
        assert_eq!(decoder.spec(), STEREO);
        let mut out = [123; 3];
        assert_eq!(decoder.decode_into(data, &mut out)?, 1);
        assert_eq!(&out[..2], expected, "{format:?}");
        assert_eq!(out[2], 123);
    }
    Ok(())
}

#[test]
fn twenty_bit_pcm_stays_left_aligned_in_three_bytes() -> Result<()> {
    let mut decoder = PcmFrameDecoder::try_new(S24Be, STEREO, Some(20))?;
    let mut out = [0; 2];
    assert_eq!(
        decoder.decode_into(&[0x80, 0, 0, 0x7f, 0xff, 0xf0], &mut out)?,
        1
    );
    assert_eq!(out, [i16::MIN, i16::MAX]);
    Ok(())
}

#[test]
fn both_float_widths_truncate_toward_zero_and_saturate() -> Result<()> {
    // These values produce nonintegral i16 samples, exactly full scale,
    // or values outside the representable range. NaN maps to silence.
    let expected = [1, -1, 0, 0, i16::MAX, i16::MIN, i16::MIN, i16::MAX];
    let values = [
        1.75f32 / 32_768.0,
        -1.75 / 32_768.0,
        f32::NAN,
        0.0,
        1.0,
        -1.0,
        f32::NEG_INFINITY,
        2.0,
    ];
    let doubles = values.map(f64::from);
    let le32 = values.map(f32::to_le_bytes);
    let be32 = values.map(f32::to_be_bytes);
    let le64 = doubles.map(f64::to_le_bytes);
    let be64 = doubles.map(f64::to_be_bytes);
    for (format, data) in [
        (F32Le, le32.as_flattened()),
        (F32Be, be32.as_flattened()),
        (F64Le, le64.as_flattened()),
        (F64Be, be64.as_flattened()),
    ] {
        let mut decoder = PcmFrameDecoder::try_new(format, STEREO, None)?;
        let mut out = [0; 8];
        assert_eq!(decoder.decode_into(data, &mut out)?, 4);
        assert_eq!(out, expected);
    }
    // A premature conversion to f32 would round this up to exactly 0.5.
    let below_half = f64::from_bits(0.5f64.to_bits() - 1);
    assert_eq!(from_f64(below_half), 16_383);
    assert_eq!(from_f64(-below_half), -16_383);
    Ok(())
}

#[test]
fn g711_segment_boundaries_and_signs() -> Result<()> {
    // Each pair differs only by the sign bit. Exercise the lowest
    // midpoint, first exponent change, and highest midpoint of each law.
    for (format, data, expected) in [
        (
            ALaw,
            [0xd5, 0x55, 0xc5, 0x45, 0xaa, 0x2a],
            [8, -8, 264, -264, 32256, -32256],
        ),
        (
            MuLaw,
            [0xff, 0x7f, 0xef, 0x6f, 0x80, 0x00],
            [0, 0, 132, -132, 32124, -32124],
        ),
    ] {
        let mut decoder = PcmFrameDecoder::try_new(format, STEREO, None)?;
        let mut out = [0; 6];
        assert_eq!(decoder.decode_into(&data, &mut out)?, 3);
        assert_eq!(out, expected);
    }
    Ok(())
}

#[test]
fn frame_stride_recovers_channel_count_without_narrowing() -> Result<()> {
    assert!(size_of::<PcmFrameDecoder>() <= size_of::<usize>() + 8);
    for (format, width) in [(U8, 1), (S16Le, 2), (S24Be, 3), (F32Le, 4), (F64Be, 8)] {
        let spec = AudioSpec {
            channels: usize::MAX / width,
            ..STEREO
        };
        let mut decoder = PcmFrameDecoder::try_new(format, spec, None)?;
        assert_eq!(decoder.spec(), spec);
        assert_eq!(
            decoder.frame_bytes().get(),
            spec.channels.checked_mul(width).expect("fits")
        );
        assert_eq!(decoder.decode_into(&[], &mut [])?, 0);
    }
    for format in [ALaw, MuLaw] {
        for bits in [8, 16] {
            let decoder = PcmFrameDecoder::try_new(format, STEREO, Some(bits))?;
            assert_eq!(decoder.spec(), STEREO);
            assert_eq!(decoder.frame_bytes().get(), 2);
        }
    }
    Ok(())
}

#[test]
fn float_overflow_saturates_at_both_extremes() {
    assert_eq!(from_f32(f32::MAX), i16::MAX);
    assert_eq!(from_f32(f32::MIN), i16::MIN);
    assert_eq!(from_f64(f64::MAX), i16::MAX);
    assert_eq!(from_f64(f64::MIN), i16::MIN);
}

#[test]
fn rejects_bad_metadata_and_incomplete_buffers_before_writing() -> Result<()> {
    for (format, bits) in [(S8, 0), (S24Le, 25), (F32Be, 16), (F64Le, 32), (ALaw, 9)] {
        assert!(PcmFrameDecoder::try_new(format, STEREO, Some(bits)).is_err());
    }
    for spec in [
        AudioSpec { rate: 0, ..STEREO },
        AudioSpec {
            channels: 0,
            ..STEREO
        },
        AudioSpec {
            channels: usize::MAX,
            ..STEREO
        },
    ] {
        assert!(PcmFrameDecoder::try_new(F64Le, spec, None).is_err());
    }

    let mut decoder = PcmFrameDecoder::try_new(S16Le, STEREO, None)?;
    let mut out = [123; 3];
    assert_eq!(decoder.decode_into(&[], &mut out)?, 0);
    for packet in [&[0; 5][..], &[0; 6], &[0; 7]] {
        assert!(matches!(
            decoder.decode_into(packet, &mut out),
            Err(Error::DecodeError(_))
        ));
    }
    assert!(matches!(
        decoder.decode_into(&[0; 8], &mut out),
        Err(Error::LimitError(_))
    ));
    assert_eq!(out, [123; 3]);
    Ok(())
}
