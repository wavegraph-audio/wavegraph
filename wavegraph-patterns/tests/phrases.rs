//! Verify that importing and compiling a phrase preserves the factory performance.
#![cfg(all(feature = "phrases", feature = "all-banks"))]

use wavegraph_patterns::{Bank, SLOTS, TICKS_PER_BEAT};
use wavegraph_sequencer::{Beat, BeatDuration, PhraseEvent};

#[test]
fn all_factory_clips_round_trip_in_performance_order() {
    let ticks = u32::from(TICKS_PER_BEAT);
    for &(bank, name) in Bank::ALL {
        for slot in 0..SLOTS {
            let clip = bank.clip(slot).expect("factory clip");
            let phrase = clip.to_phrase().expect("valid factory phrase");
            assert_eq!(
                Some(phrase.length()),
                BeatDuration::new(u32::from(clip.length()), ticks),
                "{name} slot {slot}"
            );

            // Comparing the complete stream also checks the order of controls
            // and notes sharing one tick, including the 303 slide switch.
            let events = phrase.compile().expect("compile factory phrase");
            let reversed = phrase.reverse().expect("reverse factory phrase");
            reversed.compile().expect("play backwards");
            assert_eq!(
                reversed
                    .reverse()
                    .expect("restore")
                    .compile()
                    .expect("play"),
                events,
                "{name} slot {slot}"
            );
            assert_eq!(events.len(), clip.events.len(), "{name} slot {slot}");
            for (i, (actual, source)) in events.iter().zip(clip.events).enumerate() {
                assert_eq!(
                    Some(actual.at),
                    Beat::new(u32::from(source.tick()), ticks),
                    "{name} slot {slot} event {i}"
                );
                assert_eq!(
                    actual.value,
                    PhraseEvent::Midi(source.message()),
                    "{name} slot {slot} event {i}"
                );
            }
        }
    }
}
