//! Bind musical phrases to the same catalog instruments as a running rack.
#![cfg(feature = "phrases")]

use wavegraph::{
    Beat, BeatDuration, ClipEvent, Clock, MidiMessage, Note, PatternClip, Phrase, PhraseError,
    SAMPLE_RATE, Scheduler, Step, compile_phrase,
};
use wavegraph_303::{INSTRUMENT, Parameter};
use wavegraph_core::sample::I24;
use wavegraph_core::{Event, ProcessContext, parameter::Descriptor};
use wavegraph_instrument::{Message, Setting};

const ROOT: Note = Note {
    number: 36,
    velocity: 127,
};
const FIFTH: Note = Note {
    number: 43,
    velocity: 90,
};

#[test]
fn host_import_keeps_off_grid_attacks_and_trailing_silence() {
    let clip = PatternClip {
        steps: vec![Step::new(); 16],
        slide: vec![false; 16],
        events: vec![
            ClipEvent {
                tick: 3,
                message: MidiMessage::On(ROOT),
            },
            ClipEvent {
                tick: 15,
                message: MidiMessage::Off(ROOT.number),
            },
        ],
    };
    let phrase = clip.to_phrase().expect("timed clip");
    assert_eq!(phrase.length(), BeatDuration::whole(4));
    let events = compile_phrase(&phrase, &INSTRUMENT).expect("303");
    assert_eq!(events.len(), clip.events.len());
    for (event, source) in events.iter().zip(clip.events) {
        assert_eq!(Some(event.at), Beat::new(u32::from(source.tick), 32));
        assert_eq!(event.value, Message::Midi(source.message));
    }
}

#[test]
fn destination_rechecks_the_parameter_domain() {
    let foreign = Descriptor {
        max: 20_000.0,
        ..*Parameter::Cutoff.descriptor()
    };
    let phrase = Phrase::new(BeatDuration::whole(1))
        .set(Beat::ZERO, &foreign, 15_000.0)
        .expect("accepted by original descriptor");
    assert_eq!(
        compile_phrase(&phrase, &INSTRUMENT),
        Err(PhraseError::Parameter)
    );
}

fn render(events: &[Event<Message>]) -> Vec<I24> {
    let mut voice = INSTRUMENT.instantiate(SAMPLE_RATE, &[]).expect("303");
    let mut samples = vec![I24::SILENCE; 8820];
    voice.process(&mut ProcessContext {
        frames: samples.len(),
        inputs: &[],
        outputs: &mut [&mut samples],
        events,
        emit: &mut Err,
    });
    samples
}

#[test]
fn a_native_cutoff_edit_and_triplet_slide_match_direct_playback() {
    let cutoff = Parameter::Cutoff.descriptor();
    let triplet = BeatDuration::new(1, 3).expect("triplet");
    let phrase = Phrase::new(BeatDuration::whole(1))
        .accent(Beat::ZERO, ROOT.number, triplet)
        .and_then(|p| p.set(Beat::from(triplet), cutoff, 721.5))
        .and_then(|p| p.slide(Beat::from(triplet), FIFTH, triplet))
        .expect("303 phrase");
    let bound = compile_phrase(&phrase, &INSTRUMENT).expect("valid destination");
    let mut clock = Clock::new(SAMPLE_RATE, 1);
    clock.set_tempo(120);
    let mut player = Scheduler::new(clock, &bound).expect("ordered phrase");

    // At 120 BPM one third of a beat lasts 44,100 * 60 / (120 * 3) frames.
    // Strike the new pitch while the gate of the old pitch is still high.
    let event = |frame, message| Event {
        frame,
        port: 0,
        message,
    };
    let direct = [
        event(0, Message::Midi(MidiMessage::On(ROOT))),
        event(
            7350,
            Message::Set(Setting {
                id: cutoff.id,
                value: 721.5,
            }),
        ),
        event(7350, Message::Slide(FIFTH)),
        event(7350, Message::Midi(MidiMessage::Off(ROOT.number))),
    ];
    let expected = render(&direct);
    let mut buffer = [event(0, Message::Reset); 4];
    let events = player
        .render_into(expected.len(), 0, &mut buffer)
        .expect("first block");
    assert_eq!(events, direct);
    assert!(expected.iter().any(|&sample| sample != I24::SILENCE));
    assert!(render(events) == expected);
}
