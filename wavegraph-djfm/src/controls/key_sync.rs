//! One press matches the focused deck to the other deck's current key.
//! Keep the result fixed until the player resets it or transposes manually.
//! Neither late analysis nor a change of reference can retune a live mix.

use super::{Controls, FunctionButtons, Id};
use wavegraph_media::key::Key;

/// Transposition moves the tonic around twelve pitch classes without
/// changing the mode. Euclidean remainder wraps a downward step from C.
pub(crate) fn transpose(key: Key, shift: i8) -> Key {
    let pitch = i16::from(key.tonic()).saturating_add(i16::from(shift));
    let tonic = u8::try_from(pitch.rem_euclid(12)).expect("pitch class");
    Key::new(tonic, key.mode()).expect("twelve pitch classes")
}

// Each Camelot sector contains a relative minor and major. Neighbors on
// the same ring differ by a fifth. Sector 12 and sector 1 are adjacent.
fn closest(source: Key, current: i8, reference: Key) -> Option<i8> {
    let sector = reference.camelot_index() / 2;
    (-2_i8..=2)
        .filter_map(|shift| {
            let key = transpose(source, shift);
            let gap = sector.abs_diff(key.camelot_index() / 2);
            let neighbor = key.mode() == reference.mode() && matches!(gap, 1 | 11);
            // Minimize audible movement. Break ties by preferring the
            // same sector, then the smaller offset from the recording.
            let movement = shift.abs_diff(current);
            (gap == 0 || neighbor).then_some((movement, neighbor, shift.unsigned_abs(), shift))
        })
        .min()
        .map(|(_, _, _, shift)| shift)
}

impl Controls {
    pub(super) fn can_edit_key(&self, i: usize) -> bool {
        let deck = &self.decks[i];
        !self.key_fault && deck.usb && deck.loaded()
    }

    /// Both controls take over the sounding shift, including a match
    /// chosen by LFO. A bypassed shift is only a memory for EDIT.
    pub(super) fn manual_key(&mut self, offset: i8) {
        let i = self.focus;
        self.key_synced[i] = false;
        self.load_indicator[i] = false;
        self.decks[i].semitones = offset.clamp(-2, 2);
    }

    pub(super) fn key_match(&self, i: usize) -> Option<i8> {
        let deck = &self.decks[i];
        if !self.can_edit_key(i) || !deck.key_lock {
            return None;
        }
        // A second tap must still work if the reference has gone away.
        if self.key_synced[i] {
            return Some(0);
        }
        let other = &self.decks[i ^ 1];
        if !other.usb || !other.loaded() || !other.key_lock {
            return None;
        }
        let reference = transpose(self.keys[i ^ 1]?, other.semitones);
        closest(self.keys[i]?, deck.semitones, reference)
    }

    pub(super) fn edit_key(&mut self, buttons: &FunctionButtons, turn: i8) {
        let i = self.focus;
        if buttons[Id::Edit].pressed() || buttons[Id::Lfo].pressed() || turn != 0 {
            self.load_indicator[i] = false;
        }
        if buttons[Id::Edit].pressed() {
            self.decks[i].key_lock = !self.decks[i].key_lock;
        }
        if !self.decks[i].key_lock {
            return;
        }
        if buttons[Id::Lfo].pressed() {
            if let Some(shift) = self.key_match(i) {
                self.key_synced[i] = buttons[Id::Lfo].is_on();
                self.decks[i].semitones = shift;
            }
        } else if turn != 0 {
            self.manual_key(self.decks[i].semitones.saturating_add(turn));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_same_relative_and_neighbor_keys_within_the_vocoder_range() {
        let key = |label| Key::from_label(label).expect("fixture");
        assert_eq!(closest(key("8B"), 0, key("8A")), Some(0));
        assert_eq!(closest(key("8B"), 0, key("10A")), Some(2));
        assert_eq!(closest(key("10A"), 0, key("8B")), Some(-2));
        assert_eq!(closest(key("8B"), 0, key("11A")), None);
        assert_eq!(closest(key("12A"), 0, key("1A")), Some(0));
        assert_eq!(closest(key("1B"), 0, key("12B")), Some(0));
        assert_eq!(closest(key("8A"), 1, key("10A")), Some(2));
        assert_eq!(transpose(key("C"), -1), key("B"));
        assert_eq!(transpose(key("Bm"), 1), key("Cm"));
    }
}
