//! Exercise the shared percussion voices and timed event rendering.

use wavegraph_core::{Event, Process, ProcessContext};

#[cfg(feature = "pcm")]
#[test]
fn resetting_a_stereo_player_stops_both_channels_and_keeps_the_clip() {
    use wavegraph_voices::pcm::{Message, StereoOneShot};

    let mut player = StereoOneShot::from_pcm16le(&[1, 0, 2, 0, 3, 0, 4, 0]).expect("two frames");
    player.trigger();
    assert_eq!(player.next_frame(), [1, 2]);
    let node: &mut dyn Process<Message, i16> = &mut player;
    assert!(node.try_reset());
    assert!(node.try_reset());
    assert!(!player.is_active());
    assert_eq!(player.next_frame(), [0, 0]);
    player.trigger();
    assert_eq!(player.next_frame(), [1, 2]);
    assert_eq!(player.next_frame(), [3, 4]);
}

#[test]
fn percussion_clock_keeps_the_kits_decay_rounding() {
    use wavegraph_voices::percussion::Clock;

    let clock = Clock::new(8_000, 1).expect("positive rate");
    assert_eq!(clock.decay(0.0).to_bits(), 0);

    // At 8 kHz, 0.25 ms is two frames. Subtracting the rounded loss
    // of 1/3 leaves one f32 step less than rounding 2/3 directly.
    assert_eq!(clock.decay(0.00025).to_bits(), 0.666_666_6_f32.to_bits());
}

#[test]
fn clap_repeats_land_on_exact_frames_and_replace_pending_attacks() {
    use wavegraph_voices::percussion::{ClapBursts, Clock};

    // Count the strike as frame zero. Even at the shortest spacing the
    // direct envelope must open on four distinct frames.
    for (rate, seconds, expected) in [
        ((24_000_000, 544), 0.010, [441, 882, 1323]),
        ((44_100, 1), 0.0107, [472, 944, 1416]),
        ((1, 1), 0.0107, [1, 2, 3]),
    ] {
        let clock = Clock::new(rate.0, rate.1).expect("positive rate");
        let mut bursts = ClapBursts::new(clock, seconds);
        assert!(!bursts.next_frame());
        bursts.trigger();
        for frame in 0..2000 {
            assert_eq!(bursts.next_frame(), expected.contains(&frame), "{frame}");
            assert_eq!(bursts.is_finished(), frame >= expected[2]);
        }
    }

    // Strike again after the first repeat. The old deadline at 944 must
    // disappear, and the new final attack falls 1416 frames after the hit.
    let mut bursts = ClapBursts::new(Clock::new(44_100, 1).expect("rate"), 0.0107);
    let repeats: Vec<_> = (0..2500)
        .filter(|&frame| {
            if frame == 0 || frame == 600 {
                bursts.trigger();
            }
            bursts.next_frame()
        })
        .collect();
    assert_eq!(repeats, [472, 1072, 1544, 2016]);
}

#[test]
fn mono_events_keep_input_order_and_empty_spans() {
    let mut state = (0_u8, Vec::new());
    let mut output = [0_u8; 4];
    let events = [(0, 1), (2, 2), (2, 3), (4, 4)].map(|(frame, message)| Event {
        frame,
        port: 0,
        message,
    });
    wavegraph_voices::render_mono_events(
        &mut state,
        &mut ProcessContext {
            frames: output.len(),
            inputs: &[],
            outputs: &mut [&mut output],
            events: &events,
            emit: &mut Err,
        },
        |state, value| state.0 = value,
        |state, span| {
            state.1.push((state.0, span.len()));
            span.fill(state.0);
        },
    );
    assert_eq!(output, [1, 1, 3, 3]);
    assert_eq!(state.1, [(0, 0), (1, 2), (2, 0), (3, 2), (4, 0)]);
}

#[test]
fn bipolar_noise_reproduces_the_snare_wire_sequence() {
    use wavegraph_voices::percussion::LfsrNoise;

    let mut noise = LfsrNoise::new(0xb27a_c189);
    // First 32 outgoing bits of the original 808 snare generator, MSB first.
    for shift in (0..32).rev() {
        let bit = (0xc16f_11d6_u32 >> shift) & 1;
        assert_eq!(noise.next_frame(), if bit == 0 { -1.0 } else { 1.0 });
    }
}

#[test]
fn resonator_adds_pulses_to_the_ringing_tail() {
    use wavegraph_voices::percussion::DampedResonator;

    let mut body = DampedResonator::new(0.5, 1.0);
    body.excite(1.0, 1.25);
    assert_eq!(body.next_frame(1.0), 0.5);

    // The second strike saturates the driven component and keeps the other.
    body.excite(1.0, 1.25);
    assert_eq!(body.next_frame(1.0), 1.125);
    body.set_decay(0.5);
    assert_eq!(body.next_frame(2.0), 0.90625);
    body.stop();
    assert!(body.is_quiet(f32::EPSILON));
    assert_eq!(body.next_frame(1.0), 0.0);
}

#[test]
fn one_shot_process_retriggers_at_the_event_frame_and_suspends_its_tail() {
    use wavegraph_voices::percussion::{Strike, SweptTone};

    let mut tone = SweptTone::new(0.01, 0.0, 0.5);
    let strike = Strike {
        bend: 3.0,
        hold_frames: 2,
    };
    let run = |tone: &mut SweptTone, output: &mut [f32], events: &[Event<Strike>]| {
        tone.process(&mut ProcessContext {
            frames: output.len(),
            inputs: &[],
            outputs: &mut [output],
            events,
            emit: &mut Err,
        });
    };
    let hit = |frame| Event {
        frame,
        port: 0,
        message: strike,
    };
    let mut once = tone;
    let mut output = [0.0; 12];
    run(&mut once, &mut output, &[hit(2), hit(7)]);
    assert_eq!(&output[0..2], &[0.0; 2]);
    assert!(output[2..5].iter().all(|&s| s > 0.0));
    assert_eq!(&output[5..7], &[0.0; 2]);
    assert_eq!(output[2..5], output[7..10]);
    assert_eq!(&output[10..], &[0.0; 2]);

    run(&mut tone, &mut [], &[hit(0)]);
    let mut split = [0.0; 5];
    run(&mut tone, &mut split[..1], &[]);
    run(&mut tone, &mut split[1..], &[]);
    assert_eq!(split, output[2..7]);
}
