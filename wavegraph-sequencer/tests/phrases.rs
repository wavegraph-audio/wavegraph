//! Transform performances before they are bound to an instrument or a tempo.
#![cfg(feature = "alloc")]

use wavegraph_core::midi::{
    MidiMessage::{Control, Off, On},
    Note,
};
use wavegraph_sequencer::{
    Beat, BeatDuration, Phrase, PhraseError as Error,
    PhraseEvent::{Midi, Slide},
    Shuffle, Timed,
    clip::Event,
};

const ROOT: Note = Note {
    number: 36,
    velocity: 127,
};
const FIFTH: Note = Note {
    number: 43,
    velocity: 76,
};

fn length(n: u32, d: u32) -> BeatDuration {
    BeatDuration::new(n, d).expect("valid test duration")
}

fn beat(n: u32, d: u32) -> Beat {
    Beat::from(length(n, d))
}

#[test]
fn composition_keeps_rests_and_the_original_performance() -> Result<(), Error> {
    let bass = Phrase::new(length(2, 1)).accent(Beat::ZERO, 36, length(1, 2))?;
    let chord = bass.overlay(&bass.transpose(7)?)?;
    let events = chord.then(&Phrase::new(length(1, 1)))?.repeat(2)?;
    assert_eq!(events.length(), length(6, 1));
    let played = events.compile()?;
    assert_eq!(played.len(), 8);
    assert_eq!(played[4], Timed::new(Beat::whole(3), Midi(On(ROOT))));
    assert_eq!(
        played[5],
        Timed::new(Beat::whole(3), Midi(On(Note { number: 43, ..ROOT })))
    );
    assert_eq!(bass.compile()?.len(), 2);
    assert_eq!(chord.repeat(0)?, Phrase::new(BeatDuration::ZERO));
    assert_eq!(bass.transpose(-37), Err(Error::Midi));
    assert_eq!(bass.transpose(92), Err(Error::Midi));
    Ok(())
}

#[test]
fn reverse_reflects_each_gate_and_keeps_slide_controls_around_the_handoff() -> Result<(), Error> {
    let source = Phrase::from_clip(
        48,
        [
            Event {
                tick: 0,
                message: On(ROOT),
            },
            Event {
                tick: 16,
                message: Control(102, 127),
            },
            Event {
                tick: 16,
                message: On(FIFTH),
            },
            Event {
                tick: 16,
                message: Off(36),
            },
            Event {
                tick: 16,
                message: Control(102, 0),
            },
            Event {
                tick: 24,
                message: Off(43),
            },
        ],
    )?;
    let reversed = source.reverse()?;
    assert_eq!(
        reversed.compile()?,
        [
            Timed::new(beat(3, 4), Midi(On(FIFTH))),
            Timed::new(Beat::whole(1), Midi(Control(102, 127))),
            Timed::new(Beat::whole(1), Midi(On(ROOT))),
            Timed::new(Beat::whole(1), Midi(Off(43))),
            Timed::new(Beat::whole(1), Midi(Control(102, 0))),
            Timed::new(beat(3, 2), Midi(Off(36))),
        ]
    );
    assert_eq!(source, reversed.reverse()?);
    Ok(())
}

#[test]
fn touching_gates_retrigger_the_same_key_or_slide_to_a_new_one() -> Result<(), Error> {
    let half = length(1, 2);
    let bass = Phrase::new(length(1, 1)).note(Beat::ZERO, ROOT, half)?;
    let retrigger = Phrase::new(length(1, 1))
        .note(beat(1, 2), ROOT, half)?
        .overlay(&bass)?;
    assert_eq!(
        retrigger.compile()?,
        bass.clone().note(beat(1, 2), ROOT, half)?.compile()?
    );
    assert_eq!(bass.overlay(&bass)?.compile(), Err(Error::Overlap));
    let slide = bass
        .control(beat(1, 2), 74, 99)?
        .slide(beat(1, 2), FIFTH, half)?
        .compile()?;
    assert_eq!(slide[1].value, Midi(Control(74, 99)));
    assert_eq!(slide[2].value, Slide(FIFTH));
    assert_eq!(slide[3].value, Midi(Off(36)));
    Ok(())
}

#[test]
fn swing_and_stretch_keep_exact_boundaries() -> Result<(), Error> {
    let phrase = Phrase::new(length(7, 8))
        .note(beat(1, 4), ROOT, length(1, 4))?
        .control(beat(3, 4), 1, 10)?;
    let swung = phrase.swing(Shuffle::new(100).expect("full swing"))?;
    assert_eq!(
        swung.compile()?.iter().map(|e| e.at).collect::<Vec<_>>(),
        [beat(1, 3), beat(1, 2), beat(3, 4)]
    );
    assert_eq!(swung.stretch(3, 2)?.stretch(2, 3)?, swung);
    assert_eq!(swung.stretch(0, 1), Err(Error::Range));
    Ok(())
}

#[test]
fn humanizing_moves_a_chord_and_its_controls_together() -> Result<(), Error> {
    let phrase = Phrase::new(length(1, 1))
        .control(Beat::ZERO, 1, 1)?
        .control(beat(1, 3), 1, 2)?
        .note(beat(1, 3), ROOT, length(2, 3))?
        .note(beat(1, 3), FIFTH, length(2, 3))?;
    let amount = length(1, 64);
    let played = phrase.humanize(3, amount)?.compile()?;
    assert_eq!(played, phrase.humanize(3, amount)?.compile()?);
    assert_ne!(played, phrase.humanize(4, amount)?.compile()?);
    assert_eq!(played[0].at, Beat::ZERO);
    assert_eq!(played[1].at, played[2].at);
    assert_eq!(played[2].at, played[3].at);
    assert_eq!(played[4].at, Beat::whole(1));
    Ok(())
}

#[test]
fn cuts_restore_the_last_control_and_bound_both_halves_of_a_gate() -> Result<(), Error> {
    let phrase = Phrase::new(length(4, 1))
        .control(Beat::whole(1), 74, 90)?
        .control(Beat::ZERO, 74, 12)?
        .note(Beat::whole(1), ROOT, length(3, 1))?;
    let cut = phrase.slice(Beat::whole(2)..Beat::whole(3))?;
    assert_eq!(
        cut.compile()?,
        [
            Timed::new(Beat::ZERO, Midi(Control(74, 90))),
            Timed::new(Beat::ZERO, Midi(On(ROOT))),
            Timed::new(Beat::whole(1), Midi(Off(36))),
        ]
    );
    let rotated = phrase.rotate(length(5, 1))?;
    assert_eq!(rotated, phrase.rotate(length(1, 1))?);
    assert_eq!(rotated.length(), phrase.length());
    let played = rotated.compile()?;
    assert_eq!(&played[..3], cut.compile()?);
    assert_eq!(
        played.last(),
        Some(&Timed::new(Beat::whole(4), Midi(Off(36))))
    );
    assert_eq!(phrase.slice(Beat::ZERO..Beat::ZERO), Err(Error::Range));
    Ok(())
}

#[test]
fn reject_malformed_performances_before_playback() {
    let empty = || Phrase::new(length(1, 1));
    assert_eq!(empty().control(Beat::ZERO, 120, 0), Err(Error::Midi));
    assert_eq!(
        empty().note(Beat::ZERO, ROOT, BeatDuration::ZERO),
        Err(Error::Range)
    );
    assert_eq!(
        empty().note(beat(1, 2), ROOT, length(1, 1)),
        Err(Error::Range)
    );
    let on = Event {
        tick: 2,
        message: On(ROOT),
    };
    let off = Event {
        tick: 1,
        message: Off(36),
    };
    assert_eq!(Phrase::from_clip(32, [on]), Err(Error::Clip));
    assert_eq!(Phrase::from_clip(32, [off]), Err(Error::Clip));
    assert_eq!(Phrase::from_clip(32, [on, off]), Err(Error::Clip));
    assert_eq!(Phrase::from_clip(32, [on, on]), Err(Error::Overlap));
}
