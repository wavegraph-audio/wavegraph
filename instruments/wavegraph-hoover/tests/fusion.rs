//! Check the two shared boundaries around Hoover's per-key signal graph.

use wavegraph_core::{
    Event,
    sample::{FromSample, I24},
};
use wavegraph_fx::{Chorus, ChorusControls};
use wavegraph_hoover::{Hoover, Message, Patch, Tuning};

#[test]
fn a_chord_matches_four_synchronized_dry_voices_through_one_chorus() {
    let tuning = Tuning::new(24_000_000, 544).expect("FM-1 sample clock");
    let patch = Patch {
        times: [3, 7, 11, 4],
        resonance: 38,
        ..Patch::HOOVER
    };
    let edit = Patch {
        pwm_rate: 87,
        cutoff: 52,
        ..patch
    };

    // Stagger the attacks around a 32-frame boundary. By frame 545 all
    // keys are holding. Changing PWM and cutoff there must preserve each
    // oscillator's phase and each resonant filter's independent history.
    let notes = [(48, 0, 961), (55, 31, 962), (58, 32, 994), (63, 65, 995)];
    let strike = |note| Message::NoteOn {
        note,
        velocity: 103,
    };
    let at = |frame, message| Event {
        frame,
        port: 0,
        message,
    };
    let mut events = vec![at(0, Message::Patch(patch)), at(545, Message::Patch(edit))];
    for (note, start, end) in notes {
        events.push(at(start, strike(note)));
        events.push(at(end, Message::NoteOff(note)));
    }
    events.sort_by_key(|e| e.frame);
    let mut mid = [0.0_f32; 1280];
    let mut side = [0.0_f32; 1280];
    Hoover::new(&tuning).process_mid_side(&mut mid, &mut side, &events);

    // Start every dry instrument at frame zero, including the wait for
    // its own key. Its PWM and noise clocks should agree with the shared
    // clocks. Sum newest first to match the bank's floating-point order.
    let mut dry = [0.0_f32; 1280];
    for (note, start, end) in notes.into_iter().rev() {
        let mut solo = Hoover::new(&tuning);
        solo.apply(Message::Patch(Patch { chorus: 0, ..patch }));
        for (i, sum) in dry.iter_mut().enumerate() {
            if i == start {
                solo.apply(strike(note));
            }
            if i == 545 {
                solo.apply(Message::Patch(Patch { chorus: 0, ..edit }));
            }
            if i == end {
                solo.apply(Message::NoteOff(note));
            }
            *sum += solo.stereo_frame()[0];
        }
    }

    // Both paths use the same oscillator and filter. Anchor their
    // attack, sustain, live edit, and release to the dry 24-bit mix
    // from the handwritten voice at 576c16b04.
    assert_eq!(
        [32, 500, 545, 693, 1001].map(|i| I24::from_sample(dry[i]).inner()),
        [-466_384, -1_079_781, -343_802, -33_110, -234_666]
    );

    // Feed just the completed sum to the MKS-50 ensemble. Its delay
    // taps must remain audible after the last envelope has stopped.
    let mut chorus = Chorus::mks50(tuning.sample_period());
    chorus.set_controls(ChorusControls::MKS50);
    for (i, sample) in dry.into_iter().enumerate() {
        let [l, r] = chorus.stereo_frame(sample);
        assert_eq!(
            [mid[i], side[i]],
            [(l + r) * 0.5, (l - r) * 0.5],
            "frame {i}"
        );
    }
    assert!(dry[1024..].iter().all(|&x| x == 0.0));
    assert!(side[1024..].iter().any(|&x| x != 0.0));
}
