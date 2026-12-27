//! The grid edits whole steps. The note editor addresses one key by its
//! position from low to high. A moving key keeps focus when it crosses a
//! neighbor. All notes in the step share one gate and one tie.
use super::{ACCENT, Cell, NORMAL, Note, PatternPage, VOICES, Voicing};

/// Stopped entry lasts until key-up. In live recording, elapsed sixteenths
/// distinguish repeated visits to the same step, even on a one-step loop.
/// Navigation and other edits close the take through `PatternPage::end`.
#[derive(Eq, PartialEq)]
pub(super) struct Take {
    channel: usize,
    step: u8,
    elapsed: Option<u32>,
}

impl Cell {
    fn from_notes(notes: Voicing, previous: Option<Self>) -> Option<Self> {
        let [Some(note), upper @ ..] = notes else {
            return None;
        };
        Some(Self {
            note,
            upper,
            literal: true,
            ..previous.unwrap_or_else(|| Self::strike(note.number, note.velocity))
        })
    }

    pub(super) fn voicing(self) -> Voicing {
        let mut notes = [None; VOICES];
        notes[0] = Some(self.note);
        notes[1..].copy_from_slice(&self.upper);
        notes
    }

    pub(super) fn len(self) -> usize {
        1 + self.upper.iter().flatten().count()
    }

    // The outer pitches bound the translation of every inner pitch. A
    // single clamped delta keeps all intervals, including across octaves.
    pub(super) fn limit(self, delta: i8) -> i8 {
        let low = self.note.number;
        let high = self
            .upper
            .iter()
            .flatten()
            .next_back()
            .map_or(low, |n| n.number);
        delta.clamp(
            -i8::try_from(low).expect("MIDI pitch"),
            i8::try_from(127 - high).expect("MIDI headroom"),
        )
    }

    fn iter_mut(&mut self) -> impl Iterator<Item = &mut Note> {
        core::iter::once(&mut self.note).chain(self.upper.iter_mut().flatten())
    }

    pub(super) fn transpose(&mut self, amount: i8) {
        for note in self.iter_mut() {
            note.number = note.number.saturating_add_signed(amount);
        }
    }

    pub(super) fn adjust_velocity(&mut self, selected: Option<usize>, delta: i8) {
        for (i, note) in self.iter_mut().enumerate() {
            if selected.is_none_or(|slot| slot == i) {
                note.velocity = note.velocity.saturating_add_signed(delta).clamp(1, 127);
            }
        }
    }

    // On the grid, move all velocities by the change in the lowest
    // note's velocity. Keep the dynamics until a key hits a limit.
    pub(super) fn set_velocity(&mut self, selected: Option<usize>, value: u8) {
        if let Some(note) = self.voicing()[selected.unwrap_or(0)] {
            let delta = i16::from(value) - i16::from(note.velocity);
            self.adjust_velocity(selected, i8::try_from(delta).expect("velocity difference"));
        }
    }

    pub(super) fn accent(&mut self, selected: Option<usize>) {
        if let Some(note) = self.voicing()[selected.unwrap_or(0)] {
            self.set_velocity(selected, if note.velocity >= 100 { NORMAL } else { ACCENT });
        }
    }
}

impl PatternPage {
    /// Publish each key immediately. Only the first change in a take
    /// replaces the undo snapshot, even if the first key was a no-op.
    pub(crate) fn record_key(&mut self, ch: usize, note: Note, clock: Option<(u8, u32)>) {
        let step = clock.map_or_else(|| self.cursor(ch), |(step, _)| step);
        if clock.is_some() && step >= self.length(ch) {
            self.end();
            self.notice("WAIT FOR BAR");
            return;
        }
        let take = Take {
            channel: ch,
            step,
            elapsed: clock.map(|(_, count)| count),
        };
        let previous = if self.take.as_ref() == Some(&take) {
            self.notice("");
            self.cell(ch, step, 0)
        } else {
            self.end();
            self.take = Some(take);
            self.selected_note = None;
            self.tools = false;
            None
        };
        let mut notes = previous.map_or(crate::edit::EMPTY, Cell::voicing);
        if Self::insert_key(&mut notes, note, self.instrument(ch).polyphony()) {
            let cell = Cell::from_notes(notes, previous).expect("inserted a key");
            self.tracks[ch].pitch = cell.note.number;
            self.write(ch, step, 0, Some(cell));
        } else {
            self.notice("CHORD FULL");
        }
    }

    pub(super) fn taking_here(&self, ch: usize) -> bool {
        self.take
            .as_ref()
            .is_some_and(|take| take.channel == ch && take.step == self.cursor(ch))
    }

    pub(crate) fn keys_released(&mut self, ch: usize) {
        if self
            .take
            .as_ref()
            .is_some_and(|take| take.channel == ch && take.elapsed.is_none())
        {
            self.take = None;
            self.changed = false;
            self.advance(ch);
        }
    }

    /// One pitch occupies one slot. Restriking it changes its velocity,
    /// including when all voices are already occupied.
    fn insert_key(notes: &mut Voicing, note: Note, limit: usize) -> bool {
        let Some(slot) = notes[..limit]
            .iter_mut()
            .find(|n| n.is_none_or(|n| n.number == note.number))
        else {
            return false;
        };
        *slot = Some(note);
        notes.sort_unstable_by_key(|n| n.map_or(u8::MAX, |note| note.number));
        true
    }

    pub(crate) fn editing_notes(&self) -> bool {
        self.selected_note.is_some()
    }

    pub(crate) fn toggle_notes(&mut self, ch: usize) {
        self.end();
        self.tools = false;
        self.recording = false;
        self.selected_note =
            (self.instrument(ch).is_polyphonic() && !self.editing_notes()).then_some(0);
    }

    fn notes(&self, ch: usize) -> Voicing {
        self.current(ch).map_or([None; VOICES], Cell::voicing)
    }

    // The first unused position is an ADD key. Later empty positions are
    // disabled. The cursor can move to a shorter step while editing.
    pub(super) fn last_slot(&self, ch: usize) -> usize {
        self.current(ch)
            .map_or(0, Cell::len)
            .min(self.instrument(ch).polyphony() - 1)
    }

    pub(super) fn note_index(&self, ch: usize) -> usize {
        self.selected_note.unwrap_or(0).min(self.last_slot(ch))
    }

    pub(super) fn target_note(&self, ch: usize) -> Option<Note> {
        self.notes(ch)[self.note_index(ch)]
    }

    pub(super) fn select_note(&mut self, ch: usize, delta: i8) {
        self.end();
        let next = self
            .note_index(ch)
            .saturating_add_signed(isize::from(delta));
        self.selected_note = Some(next.min(self.last_slot(ch)));
    }

    pub(super) fn touch_note(&mut self, ch: usize, index: usize) {
        self.end();
        self.selected_note = Some(index);
        if self.target_note(ch).is_none() {
            self.toggle_note(ch);
            self.changed = true;
        }
        // Use the same drag and single-undo gesture as a held grid pad.
        self.held = Some(u8::MAX);
    }

    fn write_notes(&mut self, ch: usize, notes: Voicing, selected: Option<u8>) {
        let cell = Cell::from_notes(notes, self.current(ch));
        self.write(ch, self.cursor(ch), 0, cell);
        let index = selected
            .and_then(|pitch| {
                notes
                    .iter()
                    .position(|n| n.is_some_and(|n| n.number == pitch))
            })
            .unwrap_or_else(|| self.note_index(ch).min(cell.map_or(0, |c| c.len() - 1)));
        self.selected_note = Some(index);
        if let Some(note) = notes[index] {
            self.tracks[ch].pitch = note.number;
        }
    }

    /// An existing key updates its velocity. SHIFT removes precisely
    /// that pitch, even when a lower or higher key has focus.
    pub(crate) fn note_key(&mut self, ch: usize, note: Note, remove: bool) {
        self.end();
        let mut notes = self.notes(ch);
        if remove {
            let Some(i) = notes
                .iter()
                .position(|n| n.is_some_and(|n| n.number == note.number))
            else {
                self.notice("NOTE NOT HERE");
                return;
            };
            notes[i..].rotate_left(1);
            notes[VOICES - 1] = None;
        } else if !Self::insert_key(&mut notes, note, self.instrument(ch).polyphony()) {
            self.notice("CHORD FULL");
            return;
        }
        // A SHIFT+key below the selected pitch moves that pitch one card
        // left. Keep the knobs on it as long as the pitch still exists.
        let focus = if remove {
            self.target_note(ch).map(|n| n.number)
        } else {
            Some(note.number)
        };
        self.write_notes(ch, notes, focus);
    }

    pub(super) fn toggle_note(&mut self, ch: usize) {
        if let Some(note) = self.target_note(ch) {
            self.note_key(ch, note, true);
        } else {
            // Suggest the next minor third when adding with the panel
            // alone. At the top of the keyboard, search down for a gap.
            self.note_key(ch, self.suggest(ch), false);
        }
    }

    fn suggest(&self, ch: usize) -> Note {
        let notes = self.notes(ch);
        let pitch = notes
            .iter()
            .flatten()
            .next_back()
            .map_or(self.tracks[ch].pitch, |n| {
                n.number.saturating_add(3).min(127)
            });
        let number = (0..=pitch)
            .rev()
            .find(|p| !notes.iter().flatten().any(|n| n.number == *p))
            .expect("at least one free MIDI pitch");
        Note {
            number,
            velocity: NORMAL,
        }
    }

    pub(super) fn tune_note(&mut self, ch: usize, delta: i8) {
        self.notice("");
        if delta == 0 {
            return;
        }
        let mut notes = self.notes(ch);
        let index = self.note_index(ch);
        let note = notes[index].unwrap_or_else(|| self.suggest(ch));
        let mut pitch = note.number.saturating_add_signed(delta).min(127);
        // Skip collisions in the direction of the turn. A note can cross
        // another voice without silently replacing it or sharing its gate.
        while notes.iter().flatten().any(|n| n.number == pitch) {
            let Some(next) = pitch
                .checked_add_signed(delta.signum())
                .filter(|&x| x <= 127)
            else {
                return;
            };
            pitch = next;
        }
        notes[index] = Some(Note {
            number: pitch,
            ..note
        });
        notes.sort_unstable_by_key(|n| n.map_or(u8::MAX, |note| note.number));
        self.write_notes(ch, notes, Some(pitch));
    }
}
