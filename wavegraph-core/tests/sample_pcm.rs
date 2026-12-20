//! Raw PCM units and zero-copy access to mixer planes.
#![allow(
    clippy::cast_possible_truncation,
    reason = "Rust's saturating float casts are the reference quantizer."
)]

use wavegraph_core::sample::{I24, pcm16_from_f32};

#[test]
fn i24_slice_borrows_the_original_words() {
    let samples = [
        I24::SILENCE,
        I24::MIN,
        I24::new_unchecked(-1),
        I24::SILENCE,
        I24::MAX,
    ];
    let plane = &samples[1..];
    let words = I24::as_i32_slice(plane);
    assert_eq!(words.as_ptr(), plane.as_ptr().cast::<i32>());
    assert_eq!(words, &[-8_388_608, -1, 0, 8_388_607]);
    assert!(I24::as_i32_slice(&samples[..0]).is_empty());
}

#[test]
fn floating_pcm_matches_truncation_and_clipping() {
    for sample in [
        f32::NEG_INFINITY,
        f32::MIN,
        -8_388_609.0,
        -8_388_608.0,
        -8_388_607.5,
        -32_769.0,
        -32_768.0,
        -32_767.5,
        -1.75,
        -0.0,
        f32::from_bits(1),
        0.75,
        1.75,
        32_767.0,
        32_767.5,
        32_768.0,
        8_388_607.0,
        8_388_607.5,
        8_388_608.0,
        f32::MAX,
        f32::INFINITY,
        f32::NAN,
        -f32::NAN,
    ] {
        assert_eq!(pcm16_from_f32(sample), sample as i16);
        assert_eq!(
            I24::from_pcm_f32(sample).inner(),
            (sample as i32).clamp(I24::MIN.inner(), I24::MAX.inner())
        );
    }
}
