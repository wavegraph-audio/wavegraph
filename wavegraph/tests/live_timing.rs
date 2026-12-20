//! Check live loop edges against absolute sample times computed without a tick clock.
#![cfg(feature = "phrases")]
#![allow(clippy::arithmetic_side_effects, reason = "Bounded timing fixtures.")]

use wavegraph::{
    Beat, BeatDuration, Clock, MidiMessage, Phrase,
    live::{Part, Performance, When},
};
use wavegraph_303::INSTRUMENT;
use wavegraph_instrument::Message;

fn note_edge(message: Message) -> Option<bool> {
    match message {
        Message::Midi(MidiMessage::On(_)) => Some(true),
        Message::Midi(MidiMessage::Off(_)) => Some(false),
        _ => None,
    }
}

#[test]
fn fractional_loop_and_delayed_strike_stay_in_phase_on_the_fm1() {
    // A seventh of a beat spans 11/77 beats. Rest for 7/77 and sound
    // the remaining 4/77 so the release hits the exact loop boundary.
    let phrase = Phrase::new(BeatDuration::new(1, 7).expect("seventh"))
        .accent(
            Beat::new(1, 11).expect("eleventh"),
            36,
            BeatDuration::new(4, 77).expect("gate"),
        )
        .expect("bass phrase");
    let part = Part::new(&phrase, &INSTRUMENT).expect("bass part");

    // Each 1/77 beat lasts 60/(137*77) seconds at 137 BPM. Multiply by
    // the FM-1's 24 MHz / 544 sample rate before rounding each absolute edge.
    let frame = |n: u64| (n * 60 * 24_000_000).div_ceil(137 * 77 * 544);
    let expected: Vec<_> = (0..1024)
        .flat_map(|cycle| {
            [
                (frame(11 * cycle + 7), true),
                (frame(11 * cycle + 11), false),
            ]
        })
        .collect();
    let end = frame(11 * 1024) + 1;

    // The last block size spans several wraps. Beat and bar launches at
    // frame zero must start on the same downbeat as an immediate launch.
    for (block, when) in [(128, When::Now), (257, When::Beat), (8192, When::Bar)] {
        let mut clock = Clock::new(24_000_000, 544);
        clock.set_tempo(137);
        let mut live = Performance::new(clock, [("bass", &INSTRUMENT)]).expect("rack");
        live.launch("bass", &part, when).expect("launch");
        let mut edges = expected.iter();
        for start in (0..end).step_by(block) {
            let frames = block.min(usize::try_from(end - start).expect("short fixture"));
            live.render(frames, |offset, name, message| {
                assert_eq!(name, "bass");
                assert!(offset < frames);
                if let Some(on) = note_edge(message) {
                    assert_eq!(edges.next().copied(), Some((start + offset as u64, on)));
                }
            });
        }
        assert_eq!(edges.len(), 0);
    }
}

#[test]
fn a_tempo_change_preserves_the_partial_cycle_and_releases_before_retriggering() {
    let length = BeatDuration::new(1, 3).expect("triplet");
    let phrase = Phrase::new(length)
        .accent(Beat::ZERO, 36, length)
        .expect("gate");
    let part = Part::new(&phrase, &INSTRUMENT).expect("bass part");
    let mut clock = Clock::new(44_100, 1);
    clock.set_tempo(120);
    let mut live = Performance::new(clock, [("bass", &INSTRUMENT)]).expect("rack");
    live.launch("bass", &part, When::Now).expect("launch");

    // At 120 BPM the first triplet lasts 7350 frames. Halving the tempo
    // after 5001 frames doubles only the remaining 2349 frames.
    let mut edges = Vec::new();
    let mut collect = |frame, _: &str, message| {
        if let Some(on) = note_edge(message) {
            edges.push((frame, on));
        }
    };
    live.render(5001, &mut collect);
    live.set_tempo(60);
    live.render(2 * (7350 - 5001), |_, _, _| unreachable!());
    live.render(0, |_, _, _| unreachable!());
    live.render(14_701, collect);
    assert_eq!(
        edges,
        [
            (0, true),
            (0, false),
            (0, true),
            (14_700, false),
            (14_700, true)
        ]
    );
}

#[test]
fn a_launch_on_the_first_eligible_sample_uses_the_exact_grid_origin() {
    // At 1001 Hz and 120 BPM the first beat falls at frame 500.5. A
    // command after frame 500 can still join it. The next beat is at
    // frame 1001, only 500 frames after the first audible attack.
    let length = BeatDuration::whole(1);
    let phrase = Phrase::new(length)
        .accent(Beat::ZERO, 36, length)
        .expect("gate");
    let part = Part::new(&phrase, &INSTRUMENT).expect("bass part");
    let mut clock = Clock::new(1001, 1);
    clock.set_tempo(120);
    let mut live = Performance::new(clock, [("bass", &INSTRUMENT)]).expect("rack");
    live.render(501, |_, _, _| unreachable!());
    live.launch("bass", &part, When::Beat).expect("launch");
    let mut strikes = Vec::new();
    live.render(501, |frame, _, message| {
        if note_edge(message) == Some(true) {
            strikes.push(frame);
        }
    });
    assert_eq!(strikes, [0, 500]);
}

#[test]
fn a_pending_quantized_launch_tracks_tempo_through_the_block_boundary() {
    let phrase = Phrase::new(BeatDuration::whole(1))
        .accent(Beat::ZERO, 36, BeatDuration::whole(1))
        .expect("gate");
    let part = Part::new(&phrase, &INSTRUMENT).expect("bass part");
    for (when, beats) in [(When::Beat, 1), (When::Bar, 4)] {
        let mut clock = Clock::new(44_100, 1);
        clock.set_tempo(120);
        let mut live = Performance::new(clock, [("bass", &INSTRUMENT)]).expect("rack");
        live.render(5001, |_, _, _| unreachable!());
        live.launch("bass", &part, when).expect("launch");
        live.set_tempo(60);

        // At 120 BPM a beat lasts 22050 frames. The new tempo doubles
        // the distance to the next global boundary, including the partial beat.
        live.render(2 * (beats * 22_050 - 5001), |_, _, _| unreachable!());
        let mut strikes = Vec::new();
        live.render(1, |offset, _, message| {
            if let Message::Midi(MidiMessage::On(note)) = message {
                strikes.push((offset, note.number));
            }
        });
        assert_eq!(strikes, [(0, 36)]);
    }
}
