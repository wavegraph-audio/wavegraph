//! Exercise the shared percussion voices and timed event rendering.

use wavegraph_core::{Event, Process, ProcessContext};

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
