//! Copy the sounding 303 line into the generator's one-word step format.
//! Each sixteenth keeps its velocity, incoming slide, and outgoing tie.
//! Factory control automation stays on the original time grid.

use super::{Address, BAR, Edits, MidiMessage, Note, Part, TICKS_PER_STEP};
use crate::bass::CC_SLIDE;

impl Edits {
    /// Read a slice of one bar, with live and saved overrides taking priority
    /// over factory notes. The first `len` words hold the selected steps.
    /// A written rest is zero. Two attacks on one step cannot fit this format.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "At most sixteen steps within a four-bar, 512-tick clip."
    )]
    pub(super) fn capture_bass(&self, at: Address, len: u8) -> Option<[u16; 16]> {
        if at.part != Part::Bass || len == 0 || at.step.checked_add(len)? > 16 {
            return None;
        }
        let clip = at.slot.factory_clip(at.part, at.channel, at.house_m7);
        if at.bar >= clip.bars {
            return None;
        }

        // Chase only the slide controller. The first attack starts a fresh
        // gate, even if a note outside the selection slid into it.
        let mut start = u16::from(at.bar) * BAR + u16::from(at.step) * TICKS_PER_STEP;
        let first = clip.events.partition_point(|e| e.tick() < start);
        let mut slide = clip.events[..first]
            .iter()
            .rev()
            .find_map(|e| match e.message() {
                MidiMessage::Control(CC_SLIDE, value) => Some(value >= 64),
                _ => None,
            })
            .unwrap_or(false);
        let mut events = clip.events[first..].iter().peekable();
        let mut held: Option<Note> = None;
        let mut words = [0; 16];
        let mut tied = false;
        for offset in 0..len {
            let index = usize::from(offset);
            let edit = self.committed_step(Address {
                step: at.step + offset,
                ..at
            });
            if edit.edited() {
                held = None;
            }

            // MIDI order matters. The factory may release the source and
            // reset CC 102 one tick after striking the destination. Sample
            // the controller at the attack, ignoring that late release.
            let end = start + TICKS_PER_STEP;
            let mut attack = None;
            let mut carry = held;
            let mut incoming = false;
            while let Some(event) = events.next_if(|e| e.tick() < end) {
                match event.message() {
                    MidiMessage::Control(CC_SLIDE, value) => slide = value >= 64,
                    MidiMessage::On(note) if !edit.edited() => {
                        if attack.replace(note).is_some() {
                            return None;
                        }
                        incoming = slide || held.is_some();
                        held = Some(note);
                    }
                    MidiMessage::Off(pitch) if held.is_some_and(|n| n.number == pitch) => {
                        held = None;
                        if event.tick() == start {
                            carry = None;
                        }
                    }
                    _ => (),
                }
            }

            // A held factory note with no new attack becomes a repeated
            // pitch under a tie, exactly as in a recorded hold. An edited
            // step replaces all factory notes, including a written rest.
            let note = if edit.edited() {
                incoming = edit.slide().unwrap_or(false);
                let mut notes = edit.notes();
                let note = notes.next();
                if notes.next().is_some() {
                    return None;
                }
                note
            } else {
                attack.or(carry)
            };
            if let Some(note) = note {
                let mut word = u16::from_le_bytes([note.number, note.velocity]);
                // As in LanePlayback::begin_step, only a recorded or
                // generated destination accepts an edited tie. A manual
                // strike on the same pitch must still open a fresh gate.
                // Set both ends together so neither edge can leak a tie.
                if index != 0 && (carry.is_some() || (tied && edit.slide().is_some())) {
                    let previous = &mut words[index - 1];
                    if incoming || *previous & 127 == word & 127 {
                        *previous |= 0x0080;
                        if incoming {
                            word |= 0x8000;
                        }
                    }
                }
                words[index] = word;
            }
            tied = edit.tied() && note.is_some();
            start = end;
        }
        Some(words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        panel::Channel,
        sequencer::{bank::SavedSteps, pattern::Slot},
    };
    use wavegraph_patterns::bank::{Step, write_bar};

    const FIRST: Address = Address {
        channel: Channel::One,
        part: Part::Bass,
        house_m7: false,
        slot: Slot::FIRST,
        bar: 0,
        step: 0,
    };

    #[test]
    fn acid_groove_keeps_its_slide_only_when_both_notes_are_selected() {
        let edits = Edits::new();
        let at = Address { step: 6, ..FIRST };
        let a = u16::from_le_bytes([45, 82]);
        let c = u16::from_le_bytes([48, 80]);
        let pair = edits.capture_bass(at, 2).expect("A into C");
        assert_eq!(&pair[..2], &[a | 0x0080, c | 0x8000]);
        assert_eq!(edits.capture_bass(at, 1).expect("A")[0], a);
        assert_eq!(
            edits.capture_bass(Address { step: 7, ..at }, 1).expect("C")[0],
            c
        );
        assert!(!edits.has_changes());
    }

    #[test]
    fn playing_a_phrase_transfers_the_gate_and_leaves_the_other_303_alone() {
        use crate::sequencer::{
            GuitarMode, Message, Navigation, PatternPlayer, Sequencer, Track, song::Song,
        };
        use wavegraph_303::Message as Bass;

        let edits: &'static Edits = Box::leak(Box::new(Edits::new()));
        let mut seq = Sequencer::INITIAL;
        seq.transport.bpm = 150;
        seq.transport.toggle();
        let transport = seq.transport;
        let render = || {
            let mut player = PatternPlayer::new((3200, 1));
            player.edits = edits;
            let mut lead = Vec::new();
            let mut other = Vec::new();
            player
                .render(
                    1280,
                    transport,
                    &Track::rack(Navigation::INITIAL.rack.assignments),
                    [true, true, false, false],
                    |channel, event| {
                        if channel == Channel::Two {
                            other.push(event);
                        } else if let Message::Bass(
                            note @ (Bass::NoteOn { .. } | Bass::NoteOff(_)),
                        ) = event.message
                        {
                            lead.push((event.frame, note));
                        }
                        Ok(())
                    },
                    |_, _| {},
                )
                .expect("host event sinks");
            (lead, other)
        };
        let (_, before) = render();

        // Beat two starts with two rests, then A2 slides up three semitones.
        // Play D3 at step one. At 150 BPM and 3,200 Hz a sixteenth takes
        // 320 frames. Only F3 releases, three quarters through step four.
        seq.step_edit();
        seq.turn_cursor(4);
        seq.turn_entry(edits, Part::Bass, [1, 0, 0], false, &Song::INITIAL);
        seq.turn_cursor(-4);
        let key = Note {
            number: 50,
            velocity: 127,
        };
        seq.write_note(edits, FIRST, key, false, GuitarMode::Slide, &Song::INITIAL);
        let (lead, after) = render();
        let attack = |note, slide| Bass::NoteOn {
            note,
            accent: false,
            slide,
        };
        assert_eq!(
            lead,
            [
                (640, attack(50, false)),
                (960, attack(53, true)),
                (1200, Bass::NoteOff(53)),
            ]
        );
        assert!(!before.is_empty());
        assert_eq!(after, before);
    }

    #[test]
    fn live_rest_breaks_a_saved_slide_without_losing_the_sustained_accent() {
        static SAVED: SavedSteps = SavedSteps::new();
        let a = u16::from_le_bytes([45, 115]);
        let c = u16::from_le_bytes([48, 80]);
        let saved = [a | 0x80, a | 0x80, c | 0x8000, 0];
        let mut bytes = [0; 64];
        let used = write_bar(
            FIRST.bar_id(),
            None,
            |step| Step::from_packed(saved.get(usize::from(step)).copied().unwrap_or(0), None),
            &mut bytes,
        )
        .expect("packed bar");
        SAVED.install(&bytes[..used]);
        let edits = Edits::with_saved(&SAVED);
        assert_eq!(&edits.capture_bass(FIRST, 4).expect("saved")[..4], &saved);
        let at = Address { step: 2, ..FIRST };
        let key = Note {
            number: 45,
            velocity: 115,
        };
        assert!(edits.write(at, key, false));
        assert_eq!(
            &edits.capture_bass(FIRST, 4).expect("retrigger")[..4],
            &[a | 0x80, a, a, 0]
        );
        assert!(edits.write(at, key, true));
        assert_eq!(
            &edits.capture_bass(FIRST, 4).expect("live")[..4],
            &[a | 0x80, a, 0, 0]
        );
        assert!(edits.restore(at));
        assert_eq!(
            &edits.capture_bass(FIRST, 4).expect("restored")[..4],
            &saved
        );
    }

    #[test]
    fn both_factory_303_banks_fit_the_grid() {
        let edits = Edits::new();
        for channel in [Channel::One, Channel::Two] {
            for (_, slot) in Slot::KEYS {
                for bar in 0..slot.factory_clip(Part::Bass, channel, false).bars {
                    let at = Address {
                        channel,
                        slot,
                        bar,
                        ..FIRST
                    };
                    let words = edits.capture_bass(at, 16).expect("factory bar");
                    assert_eq!(words[0] & 0x8000, 0);
                    assert_eq!(words[15] & 0x80, 0);
                }
            }
        }
    }
}
