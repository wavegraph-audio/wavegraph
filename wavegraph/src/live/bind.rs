//! Bind a complete cycle before publishing it to a player. A remote client
//! can supply the individual edges that a local phrase compiler would emit.

use super::Part;
use crate::{Beat, BeatDuration, MidiMessage, PhraseError, PhraseEvent, Timed, sequencer};
use wavegraph_instrument::{InstrumentDefinition, Message, Notes};

impl Part {
    pub(crate) fn from_events(
        length: BeatDuration,
        events: Vec<Timed<PhraseEvent>>,
        instrument: &InstrumentDefinition,
    ) -> Result<Self, PhraseError> {
        if length == BeatDuration::ZERO {
            return Err(PhraseError::Range);
        }
        let mut events = sequencer::bind_events(events, instrument)?;

        // Binding checked all MIDI bytes, so each key indexes one gate.
        // Keep the sender's order for simultaneous events, including a
        // slide to a new pitch just before the old pitch is released.
        let mut held = [None; 128];
        let mut previous = Beat::ZERO;
        let mut slide = false;
        for event in &mut events {
            let at = event.at;
            if at < previous || at > Beat::from(length) {
                return Err(PhraseError::Clip);
            }
            previous = at;
            match event.value {
                Message::Midi(MidiMessage::On(note)) | Message::Slide(note) => {
                    if held[usize::from(note.number)].replace(at).is_some() {
                        return Err(PhraseError::Overlap);
                    }
                    if slide {
                        event.value = Message::Slide(note);
                    }
                }
                Message::Midi(MidiMessage::Off(number)) => {
                    let on = held[usize::from(number)].take().ok_or(PhraseError::Clip)?;
                    if on == at {
                        return Err(PhraseError::Clip);
                    }
                }
                Message::Midi(MidiMessage::Control(cc, value)) => {
                    // Keep the bass slide latch local to this loop so
                    // manual notes cannot inherit it between CC102 edges.
                    if matches!(instrument.notes, Notes::Bass)
                        && cc == wavegraph_303::tb03::SLIDE_CC
                    {
                        slide = value >= 64;
                    }
                    event.value = Message::ClipControl(cc, value);
                }
                _ => {}
            }
        }
        if held.iter().any(Option::is_some) {
            return Err(PhraseError::Clip);
        }
        Ok(Self {
            kind: instrument.kind,
            length,
            events,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        MidiMessage::{Control, Off, On},
        Note,
        PhraseEvent::{Midi, Set, Slide},
    };
    use wavegraph_303::{INSTRUMENT, Parameter};

    const KEY: Note = Note {
        number: 36,
        velocity: 127,
    };

    fn bind(edges: &[(u32, PhraseEvent)]) -> Result<Part, PhraseError> {
        let events = edges
            .iter()
            .map(|&(at, value)| Timed::new(Beat::whole(at), value))
            .collect();
        Part::from_events(BeatDuration::whole(2), events, &INSTRUMENT)
    }

    #[test]
    fn reject_unordered_unpaired_and_overlapping_edges() {
        let on = Midi(On(KEY));
        let off = Midi(Off(KEY.number));
        for events in [
            &[(0, off)][..],
            &[(0, on)],
            &[(1, on), (1, off)],
            &[(1, on), (0, off)],
            &[(0, on), (3, off)],
        ] {
            assert_eq!(bind(events).expect_err("invalid gate"), PhraseError::Clip);
        }
        assert_eq!(
            bind(&[(0, on), (1, Slide(KEY)), (2, off)]).expect_err("overlap"),
            PhraseError::Overlap
        );
    }

    #[test]
    fn reject_invalid_data_before_indexing_keys_or_setting_controls() {
        for event in [
            Midi(Off(128)),
            Midi(Control(120, 0)),
            Midi(Control(102, 128)),
            Slide(Note { number: 128, ..KEY }),
            Slide(Note { velocity: 0, ..KEY }),
        ] {
            assert_eq!(
                bind(&[(0, event)]).expect_err("invalid MIDI"),
                PhraseError::Midi
            );
        }
        let bad = Set {
            parameter: Parameter::Cutoff.descriptor().id,
            value: f32::NAN,
        };
        assert_eq!(bind(&[(0, bad)]).expect_err("NaN"), PhraseError::Parameter);
        let drum = vec![
            Timed::new(Beat::ZERO, Slide(KEY)),
            Timed::new(Beat::whole(1), Midi(Off(KEY.number))),
        ];
        assert_eq!(
            Part::from_events(BeatDuration::whole(1), drum, &wavegraph_909::INSTRUMENT)
                .expect_err("drum slide"),
            PhraseError::Midi
        );
    }

    #[test]
    fn preserve_slide_order_and_allow_release_on_cycle_end() {
        let part = bind(&[
            (0, Midi(Control(102, 127))),
            (0, Midi(On(KEY))),
            (0, Midi(Control(102, 0))),
            (2, Midi(Off(KEY.number))),
        ])
        .expect("valid imported slide");
        assert_eq!(
            part.events
                .iter()
                .map(|edge| edge.value)
                .collect::<Vec<_>>(),
            [
                Message::ClipControl(102, 127),
                Message::Slide(KEY),
                Message::ClipControl(102, 0),
                Message::Midi(Off(KEY.number))
            ]
        );
    }
}
