use super::*;
use core::num::NonZeroU16;

fn timing(tenths: u16, first_transient: Option<usize>) -> BeatTiming {
    BeatTiming {
        bpm: NonZeroU16::new(tenths).expect("fixture BPM"),
        first_transient,
    }
}

fn signal() -> I24 {
    I24::new_unchecked(16_384 << 8)
}
const ZERO: I24 = I24::SILENCE;

#[test]
fn fractional_bpm_and_dotted_division_set_the_stereo_echo_taps() {
    let mut storage = FxStorage::default();
    let mut fx = DeckFx::new(&mut storage);
    fx.set_settings(FxSettings {
        enabled: true,
        division: BeatDivision::DOTTED_EIGHTH,
        depth: 128,
        ..FxSettings::default()
    });
    // 44,100 * 60 / 123.4 * 0.75 rounds to 16,082 audio frames.
    let interval = 16_082;
    let mut left = vec![ZERO; interval * 2 + 1];
    let mut right = left.clone();
    right[0] = signal();
    fx.process(&mut left, &mut right, Some(timing(1234, None)), 0, 0);
    assert!(left.iter().all(|&s| s == ZERO));
    assert_eq!(right[0], signal());
    assert!(right[1..interval].iter().all(|&s| s == ZERO));
    assert_eq!(right[interval], signal());
    assert_eq!(right[interval * 2].inner(), (16_384 * 35 / 100) << 8);

    fx.reset();
    right.fill(ZERO);
    fx.process(&mut left, &mut right, Some(timing(1234, None)), 0, 0);
    assert!(right.iter().all(|&s| s == ZERO));
}

#[test]
fn slicer_arms_dry_then_follows_the_track_frame_and_punches_out() {
    let mut storage = FxStorage::default();
    let mut fx = DeckFx::new(&mut storage);
    let settings = FxSettings {
        enabled: true,
        beat: BeatEffect::Slicer,
        depth: 128,
        ..FxSettings::default()
    };
    fx.set_settings(settings);
    let mut left = [signal(); 128];
    let mut right = left;
    fx.process(&mut left, &mut right, None, 0, 0);
    assert_eq!(left, [signal(); 128]);
    assert_eq!(left, right);

    // At 125 BPM a full quarter is 21,168 frames; the gate closes halfway.
    fx.process(
        &mut left,
        &mut right,
        Some(timing(1250, Some(0))),
        10_584,
        0,
    );
    assert_eq!(left, right);
    assert!(left[32..].iter().all(|&s| s == ZERO));

    for enabled in [false, true] {
        fx.set_settings(FxSettings {
            enabled,
            ..settings
        });
        left.fill(signal());
        right.fill(signal());
        fx.process(
            &mut left,
            &mut right,
            Some(timing(1250, Some(0))),
            10_712,
            0,
        );
        assert_eq!(left, right);
        if enabled {
            assert_eq!(left.last(), Some(&ZERO));
        } else {
            assert!(left[0] > ZERO && left[0].inner() < signal().inner() / 16);
            assert!(left[..22].windows(2).all(|w| w[0] < w[1]));
            assert!(left[64..].iter().all(|&s| s == signal()));
        }
    }
}

#[test]
fn a_lost_tempo_cannot_replay_old_flanger_audio() {
    let mut storage = FxStorage::default();
    let mut fx = DeckFx::new(&mut storage);
    fx.set_settings(FxSettings {
        enabled: true,
        beat: BeatEffect::Flanger,
        depth: 128,
        ..FxSettings::default()
    });
    let tempo = Some(timing(1200, Some(0)));
    let mut left = [signal(); 160];
    let mut right = [ZERO; 160];
    fx.process(&mut left, &mut right, tempo, 0, 0);
    assert!(left.iter().any(|&s| s != signal()));
    assert_eq!(right, [ZERO; 160]);
    left.fill(ZERO);
    fx.process(&mut left, &mut right, None, 160, 0);
    left.fill(ZERO);
    fx.process(&mut left, &mut right, tempo, 320, 0);
    assert_eq!(left, [ZERO; 160]);
}

#[test]
fn channel_filter_and_reverb_work_without_analysis() {
    let mut storage = FxStorage::default();
    let mut fx = DeckFx::new(&mut storage);
    let mut left = [signal(); 2048];
    let mut right = core::array::from_fn::<_, 2048, _>(|i| {
        if i & 1 == 0 {
            signal()
        } else {
            I24::new_unchecked(-signal().inner())
        }
    });
    let original = right;
    fx.process(&mut left, &mut right, None, 0, 0);
    assert_eq!(left, [signal(); 2048]);
    assert_eq!(right, original);
    for filter in [-64, 64] {
        fx.set_settings(FxSettings {
            filter,
            ..FxSettings::default()
        });
        left.fill(signal());
        right = original;
        fx.process(&mut left, &mut right, None, 0, 0);
        let (passed, stopped) = if filter < 0 {
            (&left, &right)
        } else {
            (&right, &left)
        };
        assert!(
            passed[2000..]
                .iter()
                .all(|s| s.inner().abs() > signal().inner() * 99 / 100)
        );
        assert!(
            stopped[2000..]
                .iter()
                .all(|s| s.inner().abs() < signal().inner() / 100)
        );
    }

    fx.set_settings(FxSettings {
        reverb: 128,
        ..FxSettings::default()
    });
    fx.reset();
    left.fill(ZERO);
    right.fill(ZERO);
    left[0] = signal();
    fx.process(&mut left, &mut right, None, 0, 0);
    assert!(left[1..].iter().any(|&s| s != ZERO));
    assert_eq!(right, [ZERO; 2048]);
}

#[test]
fn reverb_edits_preserve_a_closed_slicer_on_alternating_audio() {
    let mut storage = FxStorage::default();
    let mut fx = DeckFx::new(&mut storage);
    let mut settings = FxSettings {
        enabled: true,
        depth: 128,
        beat: BeatEffect::Slicer,
        ..FxSettings::default()
    };
    let tempo = Some(timing(1250, Some(0)));
    let wave = core::array::from_fn::<_, FRAMES, _>(|i| {
        if i & 1 == 0 {
            signal()
        } else {
            I24::new_unchecked(-signal().inner())
        }
    });
    fx.set_settings(settings);
    let mut left = wave;
    let mut right = wave;
    fx.process(&mut left, &mut right, tempo, 12_000, 0);
    assert_eq!(left[FRAMES - 1], ZERO);

    settings.reverb = 64;
    fx.set_settings(settings);
    left = wave;
    right = wave;
    fx.process(&mut left, &mut right, tempo, 12_000 + FRAMES, 0);
    assert_eq!(left, [ZERO; FRAMES]);
    assert_eq!(right, left);
}

#[test]
fn cycles_wrap_on_both_sides_of_the_first_transient_after_large_seeks() {
    let clock = BeatClock {
        beats: BeatDivision::DOTTED_EIGHTH,
        bpm: 1234,
    };
    // Independent rational reference: (frame - onset) * (123.4 / 60) * 4/3 cycles per second.
    let denominator = 600 * i128::from(SAMPLE_RATE) * 3;
    for (position, onset) in [
        (0, 88_201),
        (88_200, 88_201),
        (88_201, 88_201),
        (88_202, 88_201),
        (usize::MAX, 65_537),
        (65_537, usize::MAX),
    ] {
        for fraction in [0, 6000, 9999] {
            let fixed = (position as i128 - onset as i128) * 10_000 + fraction as i128;
            let modulus = denominator * 10_000;
            let scaled = fixed * 1234 * 4;
            let expected =
                u32::try_from((scaled.rem_euclid(modulus) << 32) / modulus).expect("Q32 phase");
            // The clock quantizes the quarter note before selecting the division.
            assert!(cycle_phase(clock, position, fraction, onset).abs_diff(expected) <= 2);
        }
    }
}

#[test]
fn slicer_opens_at_the_transient_sample_across_unequal_spans() {
    const ONSET: usize = 65_537;
    let mut storage = FxStorage::default();
    let mut fx = DeckFx::new(&mut storage);
    fx.set_settings(FxSettings {
        enabled: true,
        beat: BeatEffect::Slicer,
        depth: 128,
        ..FxSettings::default()
    });
    let mut left = [signal(); 128];
    let mut right = left;
    let start = ONSET - 65;
    fx.process(&mut left, &mut right, Some(timing(1234, None)), start, 0);
    assert_eq!(left, [signal(); 128]);
    let grid = Some(timing(1234, Some(ONSET)));
    fx.process(&mut left, &mut right, grid, start, 0);
    assert_eq!(left[64], ZERO);
    assert!(left[65] > ZERO);
    assert_eq!(left[95], signal());
    let expected = left;

    // Reconstruct the same pre-onset seek and cross the transient in a different block.
    fx.reset();
    left.fill(signal());
    right.fill(signal());
    let mut position = start;
    let mut l = left.as_mut_slice();
    let mut r = right.as_mut_slice();
    for count in [47, 17, 31, 33] {
        let (block_l, rest_l) = l.split_at_mut(count);
        let (block_r, rest_r) = r.split_at_mut(count);
        fx.process(block_l, block_r, grid, position, 0);
        position += count;
        l = rest_l;
        r = rest_r;
    }
    assert_eq!(left, expected);
    assert_eq!(right, expected);
}

#[test]
fn flanger_sweep_follows_the_clip_transient_after_a_seek() {
    let mut storage = FxStorage::default();
    let mut fx = DeckFx::new(&mut storage);
    fx.set_settings(FxSettings {
        enabled: true,
        beat: BeatEffect::Flanger,
        depth: 128,
        division: BeatDivision::DOTTED_EIGHTH,
        ..FxSettings::default()
    });
    let wave = core::array::from_fn::<_, FRAMES, _>(|n| {
        I24::new_unchecked(i32::try_from(n % 31).expect("test ramp") << 16)
    });
    let mut render = |position, anchor| {
        fx.reset();
        let mut left = wave;
        let mut right = wave;
        fx.process(
            &mut left,
            &mut right,
            Some(timing(1234, anchor)),
            position,
            0,
        );
        assert_eq!(left, right);
        left
    };
    let at_zero = render(0, Some(0));
    assert_ne!(at_zero, wave);
    assert_eq!(render(54_619, None), wave);
    assert_eq!(render(54_619, Some(54_619)), at_zero);
    assert_ne!(render(54_619, Some(0)), at_zero);
}

#[test]
fn varispeed_moves_the_echo_and_opens_the_gate_at_the_source_transient() {
    const ONSET: usize = 65_537;
    for (setting, interval, crossing) in [(-800, 23_967, 70), (800, 20_417, 60)] {
        let mut storage = FxStorage::default();
        let mut fx = DeckFx::new(&mut storage);
        fx.pitch = Pitch::new(setting);
        let mut settings = FxSettings {
            enabled: true,
            depth: 128,
            ..FxSettings::default()
        };
        fx.set_settings(settings);
        let mut left = vec![ZERO; interval + 1];
        let mut right = left.clone();
        left[0] = signal();
        let grid = Some(timing(1200, Some(ONSET)));
        fx.process(&mut left, &mut right, grid, 0, 0);
        assert!(left[1..interval].iter().all(|&sample| sample == ZERO));
        assert_eq!(left[interval], signal());
        assert!(right.iter().all(|&sample| sample == ZERO));

        fx.reset();
        settings.beat = BeatEffect::Slicer;
        fx.set_settings(settings);
        let mut left = [signal(); 128];
        let mut right = left;
        // 64.4 source frames remain to the transient. Open on the first
        // output sample at or beyond it, at either end of the pitch fader.
        fx.process(&mut left, &mut right, grid, ONSET - 65, 6000);
        assert_eq!(left[crossing - 1], ZERO);
        assert!(left[crossing] > ZERO);
        assert_eq!(left, right);
    }
}
