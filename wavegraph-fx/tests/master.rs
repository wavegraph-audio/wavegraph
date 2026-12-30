//! Measure the master transfer curve, each EQ band and the limiter's recovery.
use wavegraph_core::sample::I24;
use wavegraph_core::{Event, Process, ProcessContext};
use wavegraph_fx::{Dynamics, Limiter, MasterBus, MasterControls};

const RATE: u32 = 48_000;
const RAIL: i32 = 1 << 23;

fn master() -> MasterBus {
    MasterBus::new(RATE).expect("audio clock")
}

#[test]
fn limiter_catches_either_polarity_and_resets_without_losing_the_ceiling() {
    assert!(Limiter::new(0).is_none());
    let mut limiter = Limiter::new(RATE).expect("audio clock");
    let full = 8_388_608.0;
    assert_eq!(limiter.process_sample(-2.0 * full), -full);
    assert_eq!(limiter.gain(), 0.5);
    limiter.set_ceiling_db(-100);
    assert_eq!(limiter.gain(), 0.5);
    let peak = limiter.process_sample(full);
    assert!((f64::from(peak) - f64::from(RAIL) * 10_f64.powf(-12.0 / 20.0)).abs() < 1.0);
    limiter.reset();
    assert_eq!(limiter.gain(), 1.0);
    assert_eq!(limiter.process_sample(-full), -peak);
    limiter.set_ceiling_db(1);
    assert_eq!(limiter.process_sample(8.0 * full), full);
}

#[test]
fn stereo_links_either_side_and_releases_once_per_frame() {
    for rate in [8_000_u32, 44_100, 48_000, 96_000] {
        let mut mono = Limiter::new(rate).expect("audio clock");
        let mut stereo = mono;
        for frame in [[-33_554_432.0, 8_388_608.0], [8_388_608.0, 33_554_432.0]] {
            let output = stereo.process_stereo(frame);
            assert_eq!(output, frame.map(|x| x * 0.25));
            let _ = mono.process_sample(33_554_432.0);
            let frames = u64::from(rate) * 80 / 1000;
            for _ in 0..frames {
                let probe = mono.process_sample(2.0);
                assert_eq!(stereo.process_stereo([2.0, -1.0]), [probe, -0.5 * probe]);
                assert_eq!(stereo.gain(), mono.gain());
            }
            // After one time constant 1/e of the initial 0.75 gap remains.
            assert!((f64::from(mono.gain()) - (1.0 - 0.75 / core::f64::consts::E)).abs() < 0.00001);
        }
    }
}

#[test]
fn unity_compressor_and_standalone_limiter_share_the_stereo_envelope() {
    let mut bus = master();
    let mut limiter = Limiter::new(RATE).expect("audio clock");
    for db in [0, -3, -12, -1, 0] {
        limiter.set_ceiling_db(db);
        bus.edit(MasterControls::Dynamics(Some(Dynamics {
            threshold_db: 0,
            ratio_x2: 2,
            makeup_db: 0,
            ceiling_db: db,
        })));
        for [left, right] in [[3 * RAIL, -RAIL], [0, 0], [RAIL / 4, -4 * RAIL], [64, -32]] {
            // Multiples of 32 keep the mid/side conversion exact here.
            #[allow(
                clippy::cast_precision_loss,
                reason = "Each test input fits exactly in f32."
            )]
            let frame = [left, right].map(|x| x as f32);
            let output = limiter.process_stereo(frame);
            assert_eq!(
                bus.process_stereo(0, left, right),
                output.map(I24::from_pcm_f32)
            );
            assert_eq!(bus.dynamics_gain(), limiter.gain());
        }
    }
}

#[test]
fn steady_compression_has_the_requested_db_ratio() {
    // A −6.02 dBFS tone is 17.98 dB above threshold. Allow 0.25 dB for curve interpolation.
    for ratio in [2, 3, 4, 8, 16] {
        let mut bus = master();
        bus.edit(MasterControls::Dynamics(Some(Dynamics {
            threshold_db: -24,
            ratio_x2: ratio,
            makeup_db: 0,
            ceiling_db: 0,
        })));
        let input = RAIL / 2;
        assert_eq!(bus.process_sample(input).inner(), input);
        let mut y = 0;
        for _ in 0..RATE / 2 {
            y = bus.process_sample(input).inner();
        }
        let output_db = 20.0 * (f64::from(y) / f64::from(RAIL)).log10();
        let expected_db = -24.0 + (24.0 - 20.0 * 2_f64.log10()) * 2.0 / f64::from(ratio);
        assert!(
            (output_db - expected_db).abs() < 0.25,
            "ratio {ratio}/2: {output_db} dB"
        );
    }
}

#[test]
fn limiter_reduces_following_samples_and_enforces_both_rails_after_makeup() {
    let mut bus = master();
    bus.edit(MasterControls::Dynamics(Some(Dynamics {
        threshold_db: 0,
        ratio_x2: 2,
        makeup_db: 6,
        ceiling_db: -6,
    })));
    let ceiling = f64::from(RAIL) * 10_f64.powf(-6.0 / 20.0);
    for peak in [RAIL * 3, -RAIL * 5] {
        let y = f64::from(bus.process_sample(peak).inner());
        assert!((y.abs() - ceiling).abs() < 2.0);
    }
    let quiet = RAIL / 16;
    let following = bus.process_sample(quiet).inner();
    assert!(following < quiet / 4);
    for _ in 0..RATE {
        let _ = bus.process_sample(quiet);
    }
    let recovered = bus.process_sample(quiet).inner();
    assert!((f64::from(recovered) / f64::from(quiet) - 10_f64.powf(6.0 / 20.0)).abs() < 0.005);
    assert!(bus.dynamics_gain() > 0.999);
}

#[test]
fn eq_boosts_each_band_in_its_own_frequency_range() {
    fn energy(freq: f64, bands: [i8; 3]) -> f64 {
        let mut bus = master();
        bus.edit(MasterControls::Eq(Some(bands)));
        let mut sum = 0.0;
        for i in 0..4_800 {
            let phase = core::f64::consts::TAU * freq * f64::from(i) / f64::from(RATE);
            #[allow(clippy::cast_possible_truncation, reason = "Test tone is within Q23")]
            let x = (phase.sin() * 100_000.0) as i32;
            let y = f64::from(bus.process_sample(x).inner());
            if i >= 2400 {
                sum += y * y;
            }
        }
        sum
    }
    for (freq, band) in [(40.0, 0), (900.0, 1), (12_000.0, 2)] {
        let flat = energy(freq, [0; 3]);
        for i in 0..3 {
            let mut eq = [0; 3];
            eq[i] = 6;
            let db = 10.0 * (energy(freq, eq) / flat).log10();
            if i == band {
                assert!(db > 4.0, "{freq} Hz, band {i}: {db}");
            } else {
                assert!(db < 3.0, "{freq} Hz, band {i}: {db}");
            }
        }
    }
}

#[test]
fn bypass_and_frame_stamped_edits_work_for_the_graph_node() {
    assert!(MasterBus::new(0).is_none());
    let mut bus = master();
    let x = [I24::new_unchecked(RAIL / 2); 4];
    let mut y = [I24::default(); 4];
    let event = |frame, d| Event {
        frame,
        port: 0,
        message: MasterControls::Dynamics(d),
    };
    bus.process(&mut ProcessContext {
        frames: 4,
        inputs: &[&x],
        outputs: &mut [&mut y],
        events: &[
            event(
                1,
                Some(Dynamics {
                    ceiling_db: -12,
                    ..Dynamics::GLUE
                }),
            ),
            event(3, None),
        ],
        emit: &mut Err,
    });
    assert_eq!((y[0], y[3]), (x[0], x[3]));
    assert!(y[1].inner() < x[1].inner() && y[2] == y[1]);
}

#[test]
fn silent_spans_match_scalar_state_through_decay_and_new_attacks() {
    let mut scalar = master();
    scalar.edit(MasterControls::Dynamics(Some(Dynamics::GLUE)));
    scalar.edit(MasterControls::Eq(Some([12, -3, 5])));
    let mut spans = scalar;
    for step in 0..2200 {
        let len = [0, 1, 15, 16, 17, 127, 128, 129][step % 8];
        if step == 13 || step == 2003 {
            for input in [RAIL - 1, -RAIL, RAIL / 2] {
                assert_eq!(spans.process_sample(input), scalar.process_sample(input));
            }
        }
        let mut silent = [I24::default(); 129];
        spans.process_silence(&mut silent[..len]);
        for &out in &silent[..len] {
            assert_eq!(out, scalar.process_sample(0));
        }
        assert_eq!(spans, scalar);
    }
}
