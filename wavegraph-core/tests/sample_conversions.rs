//! Check PCM alignment, bias, and quantization against known sample values.

use wavegraph_core::sample::{FromSample, I24, Sample};

#[test]
fn pcm16_round_trips_through_every_format() {
    for word in i16::MIN..=i16::MAX {
        let unsigned = word.to_sample::<u16>();
        let wide = word.to_sample::<i32>();
        let pcm = word.to_sample::<I24>();
        let single = word.to_sample::<f32>();
        let double = word.to_sample::<f64>();
        assert_eq!(i32::from(unsigned), i32::from(word) + 32_768);
        assert_eq!(wide, i32::from(word) << 16);
        assert_eq!(pcm.inner(), i32::from(word) << 8);
        assert_eq!(single, f32::from(word) / 32_768.0);
        assert_eq!(double, f64::from(single));
        assert_eq!(word, i16::from_sample(unsigned));
        assert_eq!(word, i16::from_sample(wide));
        assert_eq!(word, i16::from_sample(pcm));
        assert_eq!(word, i16::from_sample(single));
        assert_eq!(word, i16::from_sample(double));
        assert_eq!(unsigned, u16::from_sample(pcm));
        assert_eq!(unsigned, u16::from_sample(wide));
        assert_eq!(unsigned, u16::from_sample(single));
        assert_eq!(unsigned, u16::from_sample(double));
        assert_eq!(pcm, I24::from_sample(unsigned));
        assert_eq!(wide, i32::from_sample(unsigned));
        assert_eq!(single, f32::from_sample(unsigned));
        assert_eq!(double, f64::from_sample(unsigned));
    }
}

#[test]
fn integer_alignment_is_distinct_from_clipping_a_mix() {
    for word in [i32::MIN, -257, -256, -1, 0, 1, 255, 256, i32::MAX] {
        let pcm = I24::from_sample(word);
        assert_eq!(pcm.inner(), word >> 8);
        assert_eq!(pcm.to_sample::<i32>(), word & !255);
        assert_eq!(i32::from_sample(f64::from_sample(word)), word);
    }
    assert_eq!(I24::new(-8_388_609), None);
    assert_eq!(I24::new(-8_388_608), Some(I24::MIN));
    assert_eq!(I24::new(8_388_607), Some(I24::MAX));
    assert_eq!(I24::new(8_388_608), None);
}

#[test]
fn integer_pcm_constructors_clip_before_narrowing() {
    const BELOW: I24 = I24::from_pcm_i32(-8_388_609);
    const ABOVE: I24 = I24::new_unchecked(8_388_608);

    // Each overload is one count past the rail. Without clipping, the
    // eight-bit shift and i16 cast would reverse both signs.
    assert_eq!(BELOW.to_sample::<i16>(), i16::MIN);
    assert_eq!(ABOVE.to_sample::<i16>(), i16::MAX);

    for word in [
        i32::MIN,
        -8_388_609,
        -8_388_608,
        -8_388_607,
        -257,
        -256,
        -1,
        0,
        1,
        255,
        256,
        8_388_606,
        8_388_607,
        8_388_608,
        i32::MAX,
    ] {
        let expected = word.clamp(-8_388_608, 8_388_607);
        assert_eq!(I24::from_pcm_i32(word).inner(), expected);
        assert_eq!(I24::new_unchecked(word).inner(), expected);
    }
}

#[test]
fn attenuation_clamps_the_level_and_floors_the_sample() {
    for word in [
        -8_388_608, -8_388_607, -3, -1, 0, 1, 3, 8_388_606, 8_388_607,
    ] {
        let x = I24::from_pcm_i32(word);
        assert_eq!(x.attenuate(i32::MIN), I24::SILENCE);
        assert_eq!(x.attenuate(i32::MAX), x);
        for level in 0..=128 {
            let expected = word.saturating_mul(level).div_euclid(128);
            assert_eq!(x.attenuate(level).inner(), expected);
        }
    }
}

#[test]
fn interpolation_rounds_the_displacement_toward_zero() {
    let steps = core::num::NonZeroU16::new(3).expect("three steps");
    // A third of 256 counts truncates to 85 in either direction.
    assert_eq!(I24::interpolate_pcm16(-1, 0, 1, steps).inner(), -171);
    assert_eq!(I24::interpolate_pcm16(0, -1, 1, steps).inner(), -85);

    // Cover both extremes of the position before multiplying by the
    // greatest possible PCM16 difference.
    for (a, b) in [(i16::MIN, i16::MAX), (i16::MAX, i16::MIN)] {
        let at = |t| I24::interpolate_pcm16(a, b, t, core::num::NonZeroU16::MAX);
        assert_eq!(at(i64::MIN), I24::from_sample(a));
        assert_eq!(at(0), I24::from_sample(a));
        assert_eq!(at(65_535), I24::from_sample(b));
        assert_eq!(at(i64::MAX), I24::from_sample(b));
    }
}

#[test]
fn normalized_pcm_clips_instead_of_changing_sign() {
    for (value, pcm, short, wide) in [
        (f64::NEG_INFINITY, I24::MIN, i16::MIN, i32::MIN),
        (-1.0, I24::MIN, i16::MIN, i32::MIN),
        (f64::NAN, I24::SILENCE, 0, 0),
        (0.0, I24::SILENCE, 0, 0),
        (1.0, I24::MAX, i16::MAX, i32::MAX),
        (f64::INFINITY, I24::MAX, i16::MAX, i32::MAX),
    ] {
        let single = f32::from_sample(value);
        assert_eq!(I24::from_sample(value), pcm);
        assert_eq!(I24::from_sample(single), pcm);
        assert_eq!(i16::from_sample(value), short);
        assert_eq!(i16::from_sample(single), short);
        assert_eq!(i32::from_sample(value), wide);
        assert_eq!(i32::from_sample(single), wide);
    }
    // Rounding the positive i32 rail to f32 produces exactly +1.0.
    let rounded = i32::MAX.to_sample::<f32>();
    assert_eq!(rounded.to_sample::<I24>().to_sample::<i32>(), 0x7fff_ff00);
    for pcm in [I24::MIN, I24::new_unchecked(-1), I24::SILENCE, I24::MAX] {
        assert_eq!(I24::from_sample(pcm.to_sample::<f32>()), pcm);
        assert_eq!(I24::from_sample(pcm.to_sample::<f64>()), pcm);
        assert_eq!(pcm.to_sample::<I24>(), pcm);
    }
    // Preserve f64 precision across the quantization boundary.
    assert_eq!(
        I24::from_sample(0.5_f64 - f64::EPSILON).inner(),
        (1 << 22) - 1
    );
    assert_eq!(I24::from_sample(-1.75_f32 / 8_388_608.0).inner(), -1);
    assert_eq!(f64::from_sample(0.5_f32), 0.5);
}
