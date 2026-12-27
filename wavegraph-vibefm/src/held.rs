//! Key priority for overlapping VIBE note sources.
use crate::poly::{Key, Keys};
use heapless::Vec;
use wavegraph_core::midi::Note;
#[derive(Clone, Copy, Debug)]
struct Held {
    source: u8,
    channel: u8,
    note: u8,
    velocity: u8,
}

/// A pad and a MIDI keyboard can hold the same pitch. Track attacks by
/// pitch, separately from the owners, so releasing one does not restart
/// the other, even when several input changes share an audio snapshot.
pub(crate) struct HeldNotes {
    owners: Vec<Held, 128>,
    attack: [u16; 128],
}

impl HeldNotes {
    pub(crate) const fn new() -> Self {
        Self {
            owners: Vec::new(),
            attack: [0; 128],
        }
    }

    pub(crate) fn active(&self) -> Option<(u8, u8)> {
        self.owners.last().map(|held| (held.note, held.velocity))
    }

    /// If a seventh key takes a voice, keep the displaced key in the
    /// history so it sounds again when a newer key is released.
    pub(crate) fn keys(&self) -> Keys {
        let mut seen = [false; 128];
        let mut notes = self.owners.iter().rev().filter_map(|held| {
            let i = usize::from(held.note);
            if core::mem::replace(&mut seen[i], true) {
                return None;
            }
            Some(Key {
                note: Note {
                    number: held.note,
                    velocity: held.velocity,
                },
                attack: self.attack[i],
            })
        });
        core::array::from_fn(|_| notes.next())
    }

    /// Move a restrike to the front of the priority order. At capacity, retain
    /// all accepted note owners until release and ignore further new strikes.
    pub(crate) fn press(&mut self, source: u8, channel: u8, note: u8, velocity: u8) -> bool {
        if note > 127 || channel > 15 || !(1..=127).contains(&velocity) {
            return false;
        }
        self.release(source, channel, note);
        let accepted = self
            .owners
            .push(Held {
                source,
                channel,
                note,
                velocity,
            })
            .is_ok();
        if accepted {
            let id = &mut self.attack[usize::from(note)];
            *id = id.wrapping_add(1);
        }
        accepted
    }

    /// Any owner can hold a sounding pitch, including non-priority keys.
    pub(crate) fn release(&mut self, source: u8, channel: u8, note: u8) -> bool {
        let Some(index) = self
            .owners
            .iter()
            .position(|held| (held.source, held.channel, held.note) == (source, channel, note))
        else {
            return false;
        };
        self.owners.remove(index);
        true
    }

    /// Scope MIDI All Notes Off to its source and channel.
    pub(crate) fn release_channel(&mut self, source: u8, channel: u8) -> bool {
        let matches = |held: &Held| (held.source, held.channel) == (source, channel);
        let before = self.owners.len();
        self.owners.retain(|held| !matches(held));
        self.owners.len() != before
    }

    pub(crate) fn clear(&mut self) {
        self.owners.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releasing_notes_respects_the_source_and_last_strike() {
        let mut notes = HeldNotes::new();
        assert!(notes.press(0, 0, 36, 80));
        assert!(notes.press(2, 0, 36, 100));
        assert!(notes.press(2, 1, 43, 110));
        let attack = notes.keys()[1].expect("second pitch").attack;
        assert!(notes.release(2, 0, 36));
        assert_eq!(notes.keys()[1].expect("still held").attack, attack);
        assert!(!notes.release(2, 0, 36));
        assert_eq!(notes.active(), Some((43, 110)));
        assert!(notes.release_channel(2, 1));
        assert_eq!(notes.active(), Some((36, 80)));
        assert!(notes.release(0, 0, 36));
        assert_eq!(notes.active(), None);
        assert!(notes.press(0, 0, 48, 80));
        notes.clear();
        assert_eq!(notes.active(), None);
    }
}
