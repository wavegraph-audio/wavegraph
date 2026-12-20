//! Pair a clip's note edges before transforming it, then restore their
//! relative order among controllers when compiling for the audio clock.

use super::{Beat, BeatDuration, Gate, MidiMessage, Phrase, PhraseError, PhraseEvent, Timed};
use crate::{TICKS_PER_BEAT, clip};
use alloc::vec::Vec;

impl Phrase {
    /// Import one instrument's ordered 32-PPQN clip, including its final rest.
    ///
    /// Source note-ons and releases are paired by pitch. Original controllers
    /// stay in the stream, including CC102 transitions around a 303 slide.
    ///
    /// # Errors
    /// Rejects out-of-order or invalid messages, unmatched or overlapping
    /// gates on one key, and events past the clip's end.
    pub fn from_clip(
        ticks: u16,
        events: impl IntoIterator<Item = clip::Event>,
    ) -> Result<Self, PhraseError> {
        let ppqn = u32::from(TICKS_PER_BEAT);
        let length = BeatDuration::new(u32::from(ticks), ppqn).ok_or(PhraseError::Time)?;
        let mut phrase = Self::new(length);
        let mut down = [None; 128];
        let mut previous = 0;
        for clip::Event { tick, message } in events {
            if tick < previous || tick > ticks {
                return Err(PhraseError::Clip);
            }
            previous = tick;
            if message.encode(0).is_none() {
                return Err(PhraseError::Midi);
            }
            let at = Beat::new(u32::from(tick), ppqn).ok_or(PhraseError::Time)?;
            match message {
                MidiMessage::On(note) => {
                    let key = &mut down[usize::from(note.number)];
                    if key.is_some() {
                        return Err(PhraseError::Overlap);
                    }
                    *key = Some((phrase.edge(at)?, note));
                }
                MidiMessage::Off(number) => {
                    let (on, note) = down[usize::from(number)].take().ok_or(PhraseError::Clip)?;
                    if on.at == at {
                        return Err(PhraseError::Clip);
                    }
                    let off = phrase.edge(at)?;
                    phrase.gates.push(Gate {
                        on,
                        off,
                        note,
                        slide: false,
                    });
                }
                MidiMessage::Control(cc, value) => phrase = phrase.control(at, cc, value)?,
            }
        }
        if down.iter().any(Option::is_some) {
            return Err(PhraseError::Clip);
        }
        Ok(phrase)
    }

    /// Expand gates into ordered actions for [`crate::Scheduler`].
    ///
    /// Compile once, before rendering. Every edge has a unique insertion
    /// order so ties preserve the original articulation. A typed slide into
    /// a new pitch sounds before the previous gate closes at the same instant.
    /// Imported MIDI messages always retain their source order.
    ///
    /// # Errors
    /// Rejects overlapping gates on the same key. MIDI cannot independently
    /// release those voices. Returns [`PhraseError::Capacity`] on storage overflow.
    pub fn compile(&self) -> Result<Vec<Timed<PhraseEvent>>, PhraseError> {
        let mut edges = Vec::new();
        edges
            .try_reserve_exact(self.orders)
            .map_err(|_| PhraseError::Capacity)?;
        edges.extend_from_slice(&self.points);
        for gate in &self.gates {
            let attack = if gate.slide {
                PhraseEvent::Slide(gate.note)
            } else {
                PhraseEvent::Midi(MidiMessage::On(gate.note))
            };
            edges.push((gate.on, attack));
            edges.push((
                gate.off,
                PhraseEvent::Midi(MidiMessage::Off(gate.note.number)),
            ));
        }
        edges.sort_unstable_by_key(|&(edge, _)| edge);

        let mut down = [false; 128];
        for group in edges.chunk_by_mut(|(a, _), (b, _)| a.at == b.at) {
            handoff(group, &mut down)?;
        }
        let mut output: Vec<Timed<PhraseEvent>> = Vec::new();
        output
            .try_reserve_exact(edges.len())
            .map_err(|_| PhraseError::Capacity)?;
        output.extend(
            edges
                .into_iter()
                .map(|(edge, value)| Timed::new(edge.at, value)),
        );
        Ok(output)
    }
}

// A gate ending at this beat can hand off to one beginning here, including
// when the user wrote the second gate first. Never sort all releases first:
// that would erase the overlap in an imported CC102 slide.
fn handoff(
    group: &mut [(super::Edge, PhraseEvent)],
    down: &mut [bool; 128],
) -> Result<(), PhraseError> {
    use MidiMessage::{Off, On};
    use PhraseEvent::{Midi, Slide};

    let mut release = None;
    for i in 0..group.len() {
        let action = group[i].1;
        match action {
            Midi(Off(key)) => {
                down[usize::from(key)] = false;
                release = Some((i, key));
            }
            Midi(On(note)) | Slide(note) => {
                let held = &mut down[usize::from(note.number)];
                if *held {
                    // A touching retrigger needs its own release immediately
                    // before the strike. Without one, the two gates overlap.
                    let tail = &mut group[i..];
                    let end = tail
                        .iter()
                        .position(|&(_, e)| e == Midi(Off(note.number)))
                        .ok_or(PhraseError::Overlap)?;
                    tail[..=end].rotate_right(1);
                    // The release is now at i. Process the strike again at i + 1.
                    *held = false;
                    release = None;
                    continue;
                }
                *held = true;
                // Only a typed slide moves the previous release. Keep cutoff
                // edits and other controllers in place before the new attack.
                if matches!(action, Slide(_))
                    && let Some((start, key)) = release
                    && key != note.number
                {
                    group[start..=i].rotate_left(1);
                }
                release = None;
            }
            _ => {}
        }
    }
    Ok(())
}
