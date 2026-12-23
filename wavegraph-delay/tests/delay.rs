//! Check the public sample clock, filter recurrences, and physical models.
use wavegraph_delay::{
    AllpassFilter, CombFilter, DelayLine, FixedKarplusStrong, KarplusStrong, ResampledString,
    StringPitch, Waveguide,
};

#[test]
fn fractional_reads_follow_the_running_string_through_bends_and_holds() {
    // With four slots and a quarter-tick filter delay, stretching by
    // 3/2 gives 51/8 ticks per nominal cycle. Eighths of a cycle therefore
    // land on an exact 1/64-tick grid. Use an integer clock as a reference.
    let pluck = || {
        FixedKarplusStrong::pluck_weighted(&[1., -0.5, 0.25, 0.], 0.875, 0.25).expect("four slots")
    };
    let mut raw = pluck();
    let ticks: [f32; 64] = core::array::from_fn(|_| raw.tick(0.));
    let mut string = pluck().resample(1.5).expect("positive stretch");

    // Read before advancing. A zero step repeats a fractional read,
    // while a large step crosses several ticks and still feeds them back.
    let mut position = 0_u16;
    for eighths in [1_u16, 0, 2, 4, 3, 1, 4, 0, 1, 2, 3, 4, 1, 1, 1] {
        let i = usize::from(position / 64);
        let t = f32::from(position % 64) / 64.;
        let expected = ticks[i] + (ticks[i + 1] - ticks[i]) * t;
        let pitch = StringPitch::from_cycles(f32::from(eighths) / 8.);
        assert_eq!(string.sample(pitch), expected);
        position += 51 * eighths;
    }
}

#[test]
fn invalid_tuning_and_out_of_range_playback_cannot_poison_the_clock() {
    let pluck = || FixedKarplusStrong::pluck(&[1., 0., -1., 0.], 0.5).expect("four slots");
    for ratio in [0., -1., 2., f32::INFINITY, f32::MAX, f32::NAN] {
        assert!(pluck().resample(ratio).is_none());
    }

    // Bad or reversed rates hold the first tick. Infinite forward speed
    // reaches Nyquist, advancing (4 + 0.5) / 2 = 2.25 slots. Interpolate
    // one quarter of the way from the third sample (-1) to the fourth (0).
    let mut string = pluck().resample(1.).expect("original tuning");
    let mut silent = ResampledString::<4>::silent().expect("four slots");
    assert!(ResampledString::<1>::silent().is_none());
    for cycles in [f32::NAN, -1., f32::NEG_INFINITY, f32::INFINITY] {
        let pitch = StringPitch::from_cycles(cycles);
        assert_eq!(silent.sample(pitch), 0.);
        assert_eq!(string.sample(pitch), 1.);
    }
    assert_eq!(string.sample(StringPitch::default()), -0.75);
}

#[test]
fn weighted_string_wraps_the_filter_history_and_bounds_the_loss() {
    let pick = [1., 0., -1., 0.];
    for invalid in [-0.1, 1.1, f32::NAN] {
        assert!(FixedKarplusStrong::pluck_weighted(&pick, 1., invalid).is_none());
    }
    let mut string = FixedKarplusStrong::pluck_weighted(&pick, 0.5, 0.25).expect("weighted");
    for sample in [1., 0., -1., 0., 0.375, 0.125, -0.375, -0.125] {
        assert_eq!(string.tick(0.), sample);
    }
}

#[test]
fn inline_and_borrowed_strings_match_through_wrap_and_retrigger() {
    assert!(FixedKarplusStrong::pluck(&[0.], 0.99).is_none());
    assert!(FixedKarplusStrong::pluck(&[0.; 4], f32::NAN).is_none());
    assert!(FixedKarplusStrong::pluck(&[0.; 4], 1.1).is_none());
    let mut storage = [0.; 4];
    let mut borrowed = KarplusStrong::new(&mut storage, 4.5, 0.98).expect("borrowed string");
    for pick in [[1., -0.5, 0., 0.25], [-0.2, 0., 0.1, 0.3]] {
        let mut copy = pick.into_iter();
        let mut owned = FixedKarplusStrong::pluck(&pick, 0.98).expect("fixed string");
        borrowed.pluck(|| copy.next().expect("four samples"));
        for i in 0..101 {
            let drive = if i == 23 { 0.125 } else { 0. };
            assert_eq!(owned.tick(drive), borrowed.tick(drive));
        }
    }
}

#[test]
fn read_all_ages_then_write_once_per_frame() {
    assert!(DelayLine::<i16>::new(&mut []).is_none());
    let mut storage = [9_i16; 5];
    let mut line = DelayLine::new(&mut storage).expect("five slots");
    assert_eq!(line.capacity(), 5);
    let mut reference = [0_i16; 5];
    for input in -17..=17 {
        for (age, &sample) in (1..=5).zip(&reference) {
            let (newer, older) = line.read_pair(age);
            assert_eq!(newer, sample);
            assert_eq!(older, reference[age.min(4)]);
            assert_eq!(line.read(age), sample);
        }
        assert_eq!(line.read(0), reference[4]);
        assert_eq!(line.read(usize::MAX), reference[4]);
        assert_eq!(line.read_pair(usize::MAX), (reference[4], reference[4]));
        reference.rotate_right(1);
        reference[0] = input;
        line.write(input);
    }
    line.clear();
    assert_eq!(storage, [0; 5]);
}

#[test]
fn the_a3_pluck_matches_the_karplus_strong_recurrence() {
    // Compare the circular implementation to a literal history of the
    // emitted samples. A 200-frame line averages outputs 200 and 201
    // samples ago, giving a period of 200.5 without a 201st ring slot.
    let mut storage = [0.0; 200];
    let mut string = KarplusStrong::new(&mut storage, 200.5, 0.99).expect("A3");
    let mut impulse = [1.0, -1.0].into_iter();
    string.pluck(|| impulse.next().unwrap_or(0.0));
    let mut history = [0.0_f32; 4096];
    history[0] = 1.0;
    history[1] = -1.0;
    // Before frame zero the last excitation sample is zero.
    history[200] = history[0] * 0.5 * 0.99;
    for n in 201..history.len() {
        history[n] = (history[n - 200] + history[n - 201]) * 0.5 * 0.99;
    }
    for sample in history {
        assert_eq!(string.tick(0.0), sample);
    }
}

#[test]
fn fractional_taps_keep_history_order_and_interpolate_across_the_seam() {
    let mut samples = [3.0_f32, 7.0, 9.0];
    let mut line = DelayLine::from_history(&mut samples).expect("history");
    assert_eq!(line.read_frac(0.5), 6.0);
    assert_eq!(line.read_frac(1.25), 8.5);
    assert_eq!(line.read_frac(3.0), 3.0);
    line.write(13.0);
    assert_eq!(line.read_frac(1.25), 12.0);
    for delay in [0.0, 3.0, 3.25, f32::NAN, f32::INFINITY, -1.0, f32::MAX] {
        assert_eq!(line.read_frac(delay), 7.0);
    }
}

#[test]
fn interpolation_widens_pcm_before_subtraction() {
    let mut samples = [i16::MIN, i16::MAX];
    let line = DelayLine::from_history(&mut samples).expect("two slots");
    assert_eq!(line.read_frac(1.5), -0.5);
    let mut single = [0_u8];
    let mut line = DelayLine::new(&mut single).expect("single slot");
    line.write(251);
    assert_eq!(line.read(1), 251);
    assert_eq!(line.read_frac(0.75), 251.0);
}

#[test]
fn reject_unstable_filters_before_touching_storage() {
    let mut buf = [1.0; 2];
    for gain in [1.0, -1.0, 1.2, f32::NAN, f32::INFINITY] {
        assert!(CombFilter::new(&mut buf, gain).is_none());
        assert!(AllpassFilter::new(&mut buf, gain).is_none());
    }
    assert_eq!(buf, [1.0; 2]);
    assert!(AllpassFilter::new(&mut [], 0.5).is_none());
    assert!(CombFilter::new(&mut [], 0.5).is_none());
}

#[test]
fn comb_repeats_and_allpass_preserves_energy() {
    let mut a = [10.0; 3];
    let mut b = [10.0; 3];
    let mut comb = CombFilter::new(&mut a, -0.5).expect("comb");
    let mut ap = AllpassFilter::new(&mut b, 0.5).expect("allpass");

    // For g = 1/2 the allpass emits -g immediately, then 1-g^2 after
    // one lap, then g*(1-g^2). The comb has no direct term.
    let impulse = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    assert_eq!(
        impulse.map(|x| comb.tick(x)),
        [0., 0., 0., 1., 0., 0., -0.5]
    );
    assert_eq!(
        impulse.map(|x| ap.tick(x)),
        [-0.5, 0., 0., 0.75, 0., 0., 0.375]
    );
    comb.clear();
    ap.clear();
    assert_eq!(comb.tick(0.0), 0.0);
    assert_eq!(ap.tick(0.0), 0.0);

    let mut energy = ap.tick(1.0).powi(2);
    for _ in 0..90 {
        energy += ap.tick(0.0).powi(2);
    }
    assert!((energy - 1.0).abs() < 1e-6);
}

#[test]
fn moving_allpass_taps_keep_the_same_history() {
    let mut storage = [0.; 4];
    let mut filter = AllpassFilter::new(&mut storage, 0.0).expect("pure delay");
    assert_eq!(filter.tick(1.0), 0.0);
    assert_eq!(filter.tick_at(0.0, 1), 1.0);
    assert_eq!(filter.tick_frac(0.0, 2.25), 0.75);
    assert_eq!(filter.line().read(3), 1.0);
    assert_eq!(filter.tick_at(0.0, 3), 1.0);
    // A custom reader sees the old write slot before the next input
    // replaces it. The first read in the pair is one full lap old.
    let sample = filter.tick_with(2.0, |line| {
        let (a, b) = line.read_pair(0);
        a + (b - a) * -0.25
    });
    assert_eq!(sample, 1.25);
    assert_eq!(filter.line().read(1), 2.0);
}

#[test]
fn pluck_plays_the_excitation_then_the_average() {
    let mut buf = [9.; 5];
    let mut string = KarplusStrong::new(&mut buf, 4.5, 1.0).expect("four slots");
    for _ in 0..2 {
        // The last sample of the burst also precedes the first sample.
        let mut burst = [1.0, 0.0, 0.0, -1.0].into_iter();
        string.pluck(|| burst.next().expect("exactly four calls"));
        let samples: [f32; 8] = core::array::from_fn(|_| string.tick(0.0));
        assert_eq!(samples, [1., 0., 0., -1., 0., 0.5, 0., -0.5]);
        string.tick(0.75);
    }
    string.clear();
    for _ in 0..12 {
        assert_eq!(string.tick(0.0), 0.0);
    }
    assert_eq!(buf[4], 9.0);
}

#[test]
fn tuning_interpolates_after_averaging_and_injects_once() {
    let mut buf = [0.; 3];
    let mut string = KarplusStrong::new(&mut buf, 3.75, 0.5).expect("three slots");
    // A returning unit impulse first becomes [1/2, 1/2]. A quarter-frame
    // interpolation gives [3/8, 1/2, 1/8], then the gain halves each tap.
    assert_eq!(string.tick(1.0), 0.0);
    let tail: [f32; 8] = core::array::from_fn(|_| string.tick(0.0));
    assert_eq!(tail, [0., 0., 1., 0., 0., 0.1875, 0.25, 0.0625]);
    string.clear();
    assert_eq!(string.tick(0.0), 0.0);
    string.pluck(|| 0.0);
    for _ in 0..12 {
        assert_eq!(string.tick(0.0), 0.0);
    }
}

#[test]
fn invalid_string_controls_do_not_retune_or_clear_the_buffer() {
    let mut buf = [1.; 4];
    for period in [0., 2.49, 5.5, f32::NAN, f32::INFINITY, f32::MAX] {
        assert!(KarplusStrong::new(&mut buf, period, 1.0).is_none());
    }
    for gain in [-0.1, 1.01, f32::NAN] {
        assert!(KarplusStrong::new(&mut buf, 2.5, gain).is_none());
    }
    assert_eq!(buf, [1.; 4]);
    assert!(KarplusStrong::new(&mut buf, 2.5, 0.0).is_some());
}

#[test]
fn fixed_ends_invert_displacement_twice_per_round_trip() {
    assert!(Waveguide::new(&mut []).is_none());
    assert!(Waveguide::new(&mut [1.; 3]).is_none());
    let mut buf = [9.; 6];
    let mut guide = Waveguide::new(&mut buf).expect("three steps each way");
    assert_eq!(guide.one_way(), 3);
    assert_eq!(guide.pickup(0), None);
    assert_eq!(guide.pickup(3), None);
    assert_eq!(guide.pickup(usize::MAX), None);
    guide.advance(1.0, 0.0);
    for step in 1..=7 {
        let [left, right] = guide.arrivals();
        assert_eq!(right, if step == 3 { 1.0 } else { 0.0 });
        assert_eq!(left, if step == 6 { -1.0 } else { 0.0 });
        let expected = match step {
            1 | 7 => 1.0,
            5 => -1.0,
            _ => 0.0,
        };
        assert_eq!(guide.pickup(1), Some(expected));
        guide.advance(-left, -right);
    }
    guide.clear();
    assert_eq!(guide.arrivals(), [0.; 2]);
    assert_eq!(guide.pickup(1), Some(0.0));
}

#[test]
fn traveling_waves_superpose_at_the_pickup() {
    let mut buf = [0.; 8];
    let mut guide = Waveguide::new(&mut buf).expect("four steps");
    guide.advance(0.75, -0.5);
    guide.advance(0., 0.);
    assert_eq!(guide.pickup(2), Some(0.25));
}
