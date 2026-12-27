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

use wavegraph_aac::{AacFrameDecoder, AacScratch, AacStreamDecoder};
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
fn two_streams_share_dirty_scratch() -> Result<()> {
    use wavegraph_codec::dsp::complex::Complex32;

    fn check_traits<T: Send + Sync>() {}
    check_traits::<AacFrameDecoder>();
    check_traits::<AacStreamDecoder>();
    assert!(size_of::<AacStreamDecoder>() <= 8 * 1024);
    assert!(size_of::<AacFrameDecoder>() <= 28 * 1024);

    // The mono stream overwrites the stereo decoder's workspace
    // between packets. Neither decoder may retain a borrow or depend
    // on zeroes left by its previous packet.
    let mut scratch = AacScratch {
        spectra: &mut [[f32::NAN; 1024]; 2],
        pcm: &mut [f32::NAN; 2048],
        work: &mut [Complex32::new(f32::NAN, f32::NAN); 512],
    };
    let mut stereo = AacStreamDecoder::try_new(&[0x12, 0x10], 0, 0)?;
    let mut mono = AacStreamDecoder::from_adts(48_000, 1)?;
    let mut reference = AacFrameDecoder::from_adts(44_100, 2)?;
    let mut input = STEREO;
    let mut other = MONO;
    let mut output = [[0.0; 1024]; 2];
    let mut expected = [[0.0; 1024]; 2];
    while !input.is_empty() {
        let packet = next_unit(&mut input);
        let [l, r] = &mut output;
        assert!(matches!(
            stereo.decode_with_scratch(packet, &mut [l, &mut r[..1]], &mut scratch),
            Err(Error::LimitError(_))
        ));
        assert_eq!(
            stereo.decode_with_scratch(packet, &mut [l, r], &mut scratch)?,
            1024
        );
        let [a, b] = &mut expected;
        reference.decode_into(packet, &mut [a, b])?;
        for (i, &value) in output.as_flattened().iter().enumerate() {
            assert_eq!(value.to_bits(), expected.as_flattened()[i].to_bits());
        }
        if !other.is_empty() {
            let packet = next_unit(&mut other);
            mono.decode_with_scratch(packet, &mut [&mut output[0]], &mut scratch)?;
        }
    }
    assert!(other.is_empty());
    Ok(())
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

#[test]
fn configured_software_matches_long_and_short_windows() {
    use core::cell::Cell;
    use wavegraph_fft::{
        FftDirection, ForwardFft, ForwardPlans, TransformError, algorithm::Radix2,
        num_complex::Complex32,
    };

    // A borrowed Cell makes this local resource neither Send nor Sync.
    struct Counted<'a, F> {
        calls: &'a Cell<[usize; 2]>,
        plans: F,
    }

    impl<F: ForwardFft> ForwardFft for Counted<'_, F> {
        type Error = F::Error;

        fn supports(&self, len: usize) -> bool {
            self.plans.supports(len)
        }

        fn forward(&mut self, work: &mut [Complex32]) -> core::result::Result<(), Self::Error> {
            let mut count = self.calls.get();
            count[usize::from(work.len() == 64)] += 1;
            self.calls.set(count);
            self.plans.forward(work)
        }
    }

    let mut long = [Complex32::default(); 256];
    let mut short = [Complex32::default(); 32];
    let plans = [
        Radix2::new(512, FftDirection::Forward, &mut long).expect("long plan"),
        Radix2::new(64, FftDirection::Forward, &mut short).expect("short plan"),
    ];
    let decoder = || AacFrameDecoder::from_adts(44_100, 2).expect("valid configuration");
    for plan in &plans {
        let single = ForwardPlans::new(core::slice::from_ref(plan), &mut []).expect("forward");
        assert!(matches!(
            decoder().with_fft(single).map_err(Error::from),
            Err(Error::Unsupported(_))
        ));
    }
    let inverse = [plans[0].with_direction(FftDirection::Inverse)];
    assert!(matches!(
        ForwardPlans::new(&inverse, &mut []),
        Err(TransformError::InvalidDirection)
    ));

    let calls = Cell::new([0; 2]);
    let mut fft = Counted {
        calls: &calls,
        plans: ForwardPlans::new(&plans, &mut []).expect("supported lengths"),
    };
    let mut custom = decoder().with_fft(&mut fft).expect("AAC plans");
    let mut software = decoder();
    assert_eq!(custom.spec(), software.spec());
    assert_eq!(custom.max_frames(), software.max_frames());
    let mut stream = STEREO;
    for expected in [[2, 0], [2, 16]] {
        let packet = next_unit(&mut stream);
        let mut pcm = [[0.; 1024]; 2];
        let [l, r] = &mut pcm;
        let mut reference = [[0.; 1024]; 2];
        let [a, b] = &mut reference;
        custom.decode_into(packet, &mut [l, r]).expect("custom FFT");
        software.decode_into(packet, &mut [a, b]).expect("software");
        assert_eq!(calls.get(), expected);
        for (x, y) in pcm.as_flattened().iter().zip(reference.as_flattened()) {
            assert!((x - y).abs() < 1e-6);
        }
    }
    let (_, resource) = custom.into_parts();
    let mut batch = [Complex32::new(1., 1.); 128];
    assert_eq!(
        resource.forward(&mut batch),
        Err(TransformError::UnsupportedLength)
    );
    assert_eq!(batch, [Complex32::new(1., 1.); 128]);
}

#[test]
fn configured_engine_preserves_typed_failure_and_resets_history() {
    use wavegraph_codec::dsp::{ForwardFft, TransformError, complex::Complex32, mdct::DecodeError};

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Timeout(u32);

    struct Engine(u32);
    impl ForwardFft for Engine {
        type Error = Timeout;

        fn supports(&self, n: usize) -> bool {
            matches!(n, 64 | 512)
        }

        fn forward(&mut self, block: &mut [Complex32]) -> core::result::Result<(), Timeout> {
            self.0 += 1;
            block.fill(Complex32::new(1., 1.));
            if self.0 == 2 {
                return Err(Timeout(self.0));
            }
            Ok(())
        }
    }

    let packet = next_unit(&mut &STEREO[..]);
    let new = || AacFrameDecoder::from_adts(44_100, 2).expect("configuration");
    let mut configured = new().with_fft(Engine(0)).expect("both plans available");
    let [mut l, mut r] = [[0.; 1024]; 2];
    assert_eq!(
        configured.decode_into(packet, &mut [&mut l, &mut r]),
        Err(DecodeError::Transform(TransformError::Backend(Timeout(2))))
    );
    let (mut decoder, engine) = configured.into_parts();
    assert_eq!(engine.0, 2);
    decoder
        .decode_into(packet, &mut [&mut l, &mut r])
        .expect("software retry");
    let [mut a, mut b] = [[0.; 1024]; 2];
    new()
        .decode_into(packet, &mut [&mut a, &mut b])
        .expect("fresh");
    assert_eq!([l, r], [a, b]);
}

#[test]
fn planner_plans_drive_long_and_short_windows() {
    use wavegraph_fft::{FftPlanner, ForwardPlans, num_complex::Complex32};

    let mut planner = FftPlanner::<f32>::new();
    let plans = [512, 64].map(|n| planner.plan_fft_forward(n).expect("planned FFT"));
    let work = plans.iter().map(|p| p.get_inplace_scratch_len()).max();
    let mut scratch = vec![Complex32::default(); work.unwrap_or(0)];
    let fft = ForwardPlans::new(&plans, &mut scratch).expect("shared plans");

    let decoder = || AacFrameDecoder::from_adts(44_100, 2).expect("valid configuration");
    let mut planned = decoder().with_fft(fft).expect("both lengths");
    let mut software = decoder();
    let mut stream = STEREO;
    // A long window, then eight short windows.
    for _ in 0..2 {
        let packet = next_unit(&mut stream);
        let [mut l, mut r] = [[0.; 1024]; 2];
        let [mut a, mut b] = [[0.; 1024]; 2];
        planned
            .decode_into(packet, &mut [&mut l, &mut r])
            .expect("planned FFT");
        software
            .decode_into(packet, &mut [&mut a, &mut b])
            .expect("software");
        for (x, y) in l.iter().chain(&r).zip(a.iter().chain(&b)) {
            assert!((x - y).abs() < 1e-5);
        }
    }
}

#[test]
fn rejected_transform_returns_the_decoder_mid_stream() {
    use wavegraph_fft::{FftDirection, ForwardPlans, algorithm::Radix2, num_complex::Complex32};

    let decoder = || AacFrameDecoder::from_adts(44_100, 2).expect("valid configuration");
    let mut stream = STEREO;
    let [first, second] = [next_unit(&mut stream), next_unit(&mut stream)];
    let [mut l, mut r] = [[0.; 1024]; 2];
    let [mut a, mut b] = [[0.; 1024]; 2];
    let mut used = decoder();
    let mut uninterrupted = decoder();
    used.decode_into(first, &mut [&mut l, &mut r])
        .expect("first unit");
    uninterrupted
        .decode_into(first, &mut [&mut a, &mut b])
        .expect("first unit");

    // Only the long length is available, so attachment fails.
    let mut roots = [Complex32::default(); 256];
    let plans = [Radix2::new(512, FftDirection::Forward, &mut roots).expect("long plan")];
    let fft = ForwardPlans::new(&plans, &mut []).expect("forward");
    let rejected = used.with_fft(fft).expect_err("no short transform");
    let mut used = rejected.into_decoder();

    used.decode_into(second, &mut [&mut l, &mut r])
        .expect("second unit");
    uninterrupted
        .decode_into(second, &mut [&mut a, &mut b])
        .expect("second unit");
    assert!(
        l.iter()
            .chain(&r)
            .zip(a.iter().chain(&b))
            .all(|(x, y)| x.to_bits() == y.to_bits())
    );
    // A reset decoder would differ here, so the history did survive.
    let mut fresh = decoder();
    let [mut c, mut d] = [[0.; 1024]; 2];
    fresh
        .decode_into(second, &mut [&mut c, &mut d])
        .expect("second unit alone");
    assert_ne!((c, d), (a, b));
}
