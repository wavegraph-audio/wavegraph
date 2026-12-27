//! The panel edits one clip per instrument. Each voice reads through to
//! its own factory strike until the player explicitly replaces or erases it.
//! Tracker operations use the same effective cells as the visible grid.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "The catalog has 16 slots, 1-4 bars per phrase, six voices and 7-bit notes."
)]

mod grid;
mod notes;
use crate::{
    edit::{BassEdit, Edit, Pattern, Phrase, Score, Voicing, drum_lane},
    instrument::{Assignment, Instrument},
    link::drum_note,
    poly::VOICES,
};
pub(crate) use grid::Hit;
use wavegraph_core::midi::{MidiMessage, Note};
use wavegraph_patterns::{Bank, SLOTS};
use wavegraph_sequencer::{Shuffle, TICKS_PER_STEP, block::Span, drum::DrumEdit};

const BAR: u8 = 16;
const NORMAL: u8 = 88;
const ACCENT: u8 = 116;
const GATE: u8 = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tool {
    Mark,
    Copy,
    Paste,
    Ramp,
    Undo,
    Restore,
    Clear,
    Slide,
    Accent,
    Duplicate,
    New,
    Reset,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Cell {
    pub(crate) note: Note,
    // Store the lowest key exactly once. Every row operation then moves
    // its upper voices and articulation together with that key.
    upper: [Option<Note>; VOICES - 1],
    // Preserve explicit one-note voicings through grid edits and copy.
    literal: bool,
    pub(crate) gate: u8,
    pub(crate) slide: bool,
}

impl Cell {
    fn strike(number: u8, velocity: u8) -> Self {
        Self {
            note: Note { number, velocity },
            upper: [None; VOICES - 1],
            literal: false,
            gate: GATE,
            slide: false,
        }
    }
}

type Row = [Option<Cell>; 16];

struct Track {
    slot: u8,
    bars: u8,
    cursor: u8,
    voice: usize,
    pitch: u8,
    anchor: Option<u8>,
    factory: Pattern,
}

impl Track {
    /// Project only the visible attacks. The audio cursor still reads
    /// original controller events and releases at their exact ticks.
    fn load(model: usize, slot: u8) -> Self {
        let clip = Bank::ACID_RACK[model]
            .clip(usize::from(slot))
            .expect("factory slot");
        let mut factory = [Edit::INHERIT; 64];
        let mut active = [None; 128];
        for event in clip.events {
            let tick = event.tick();
            let i = usize::from(tick / TICKS_PER_STEP);
            match event.message() {
                MidiMessage::On(note) if model < 2 => {
                    active[usize::from(note.number)] = Some(tick);
                    factory[i] = Edit::INHERIT.with_bass(BassEdit::Play {
                        note,
                        gate: GATE,
                        slide: false,
                    });
                }
                MidiMessage::Off(pitch) if model < 2 => {
                    // A factory slide releases the old pitch one tick after
                    // the next attack. Associate that overlap with its source.
                    if let Some(start) = active[usize::from(pitch)].take() {
                        let cell = &mut factory[usize::from(start / TICKS_PER_STEP)];
                        if let BassEdit::Play { note, .. } = cell.bass() {
                            let ticks = tick - start;
                            *cell = cell.with_bass(BassEdit::Play {
                                note,
                                gate: u8::try_from(ticks.clamp(1, TICKS_PER_STEP))
                                    .expect("one step"),
                                slide: ticks > TICKS_PER_STEP,
                            });
                        }
                    }
                }
                MidiMessage::On(note) => {
                    if let Some(v) = drum_lane(model, note.number) {
                        factory[i] = factory[i].with_drum(v, Some(note.velocity));
                    }
                }
                _ => {}
            }
        }
        Self {
            slot,
            bars: clip.bars,
            cursor: 0,
            voice: 0,
            anchor: None,
            factory,
            pitch: if model == 0 { 36 } else { 48 },
        }
    }

    fn first(&self) -> u8 {
        self.cursor / BAR * BAR
    }

    fn span(&self) -> Option<Span> {
        let start = self.anchor?;
        let end = self.cursor % BAR;
        Span::new(start.min(end), start.abs_diff(end) + 1)
    }
}

struct Clipboard {
    melodic: bool,
    row: Row,
    span: Span,
}

struct Undo {
    slot: u8,
    before: Phrase,
}

/// Only the active bank participates in the three shared snapshots.
/// Reserve space for the others, but initialize each only on first use.
/// Constructing all the inactive banks together would put another copy
/// of their contents on the Wasm stack during startup.
type Inactive = heapless::Vec<Parked, { Instrument::ALL.len() - 1 }>;

// In the firmware these banks live in static storage. Debug tests build
// several complete racks on one thread, so put each strip's backing
// storage on the heap there and exercise the same bounded vector.
#[cfg(test)]
extern crate alloc;
#[cfg(test)]
type Banks = alloc::boxed::Box<Inactive>;
#[cfg(not(test))]
type Banks = Inactive;

struct Parked {
    instrument: Instrument,
    slot: u8,
    phrases: [Phrase; SLOTS],
}

impl Parked {
    // A strip never parks its active instrument. On a swap, reuse the
    // incoming instrument's slot to park the outgoing one.
    fn acquire(banks: &mut Inactive, instrument: Instrument) -> &mut Self {
        if let Some(index) = banks.iter().position(|bank| bank.instrument == instrument) {
            return &mut banks[index];
        }
        banks
            .push_mut(Self {
                instrument,
                slot: 0,
                phrases: [Phrase::FACTORY; SLOTS],
            })
            .unwrap_or_else(|_| unreachable!("one bank per inactive instrument"))
    }
}

pub(crate) struct PatternPage {
    assignments: [Assignment; 4],
    parked: [Banks; 4],
    tracks: [Track; 4],
    pub(crate) score: Score,
    undo: [Option<Undo>; 4],
    clipboard: Option<Clipboard>,
    pub(crate) tools: bool,
    pub(crate) focus: Tool,
    pub(crate) recording: bool,
    pub(crate) shuffle: Shuffle,
    confirm: Option<Tool>,
    message: &'static str,
    // A held pad, a touch drag, or a sequence of keys on the same
    // sixteenth keeps one undo snapshot until the gesture ends.
    held: Option<u8>,
    erase_on_release: bool,
    changed: bool,
    // A selected note distinguishes the note editor from the step grid.
    selected_note: Option<usize>,
    take: Option<notes::Take>,
}

impl Default for PatternPage {
    fn default() -> Self {
        Self {
            assignments: Assignment::initial(),
            #[cfg(not(test))]
            parked: [const { Inactive::new() }; 4],
            #[cfg(test)]
            parked: core::array::from_fn(|_| Banks::default()),
            tracks: core::array::from_fn(|ch| Track::load(Instrument::DEFAULTS[ch].model(ch), 0)),
            score: Score::EMPTY,
            undo: core::array::from_fn(|_| None),
            clipboard: None,
            tools: false,
            focus: Tool::Mark,
            recording: false,
            shuffle: Shuffle::default(),
            confirm: None,
            message: "",
            held: None,
            erase_on_release: false,
            changed: false,
            selected_note: None,
            take: None,
        }
    }
}

impl PatternPage {
    pub(crate) fn assignments(&self) -> [Assignment; 4] {
        self.assignments
    }

    pub(crate) fn instrument(&self, ch: usize) -> Instrument {
        self.assignments[ch].instrument
    }

    fn model(&self, ch: usize) -> usize {
        self.instrument(ch).model(ch)
    }

    pub(crate) fn assign(&mut self, ch: usize, next: Instrument) {
        let old = self.instrument(ch);
        if old == next {
            return;
        }
        self.channel_changed();
        self.recording = false;
        self.tools = false;
        self.undo[ch] = None;
        let other = Parked::acquire(&mut self.parked[ch], next);
        self.score.exchange(ch, &mut other.phrases);
        other.instrument = old;
        let next_slot = core::mem::replace(&mut other.slot, self.tracks[ch].slot);
        self.tracks[ch] = Track::load(next.model(ch), next_slot);
        self.assignments[ch].change(next);
    }

    fn parked(&self, ch: usize, instrument: Instrument) -> Option<&Parked> {
        self.parked[ch].iter().find(|p| p.instrument == instrument)
    }

    /// An older file format can omit a bank only when every strip would
    /// reconstruct that exact state from the factory defaults.
    pub(crate) fn can_omit_bank(&self, instrument: Instrument) -> bool {
        (0..self.tracks.len()).all(|ch| {
            self.instrument(ch) != instrument
                && self.parked(ch, instrument).is_none_or(|bank| {
                    bank.slot == 0 && bank.phrases.iter().all(|phrase| *phrase == Phrase::FACTORY)
                })
        })
    }

    pub(crate) fn bank_slot(&self, ch: usize, instrument: Instrument) -> u8 {
        if self.instrument(ch) == instrument {
            self.slot(ch)
        } else {
            self.parked(ch, instrument).map_or(0, |p| p.slot)
        }
    }

    pub(crate) fn bank_phrase(&self, ch: usize, instrument: Instrument, slot: u8) -> &Phrase {
        if self.instrument(ch) == instrument {
            self.score.get(ch, slot)
        } else {
            self.parked(ch, instrument)
                .map_or(&Phrase::FACTORY, |p| &p.phrases[usize::from(slot)])
        }
    }

    /// Banks absent from a validated older project start at factory state.
    pub(crate) fn clear_inactive(&mut self) {
        for banks in &mut self.parked {
            banks.clear();
        }
    }

    pub(crate) fn restore_phrase(
        &mut self,
        ch: usize,
        instrument: Instrument,
        selected: u8,
        slot: u8,
        phrase: Phrase,
    ) {
        if self.instrument(ch) == instrument {
            self.select(ch, selected);
            self.score.replace(ch, slot, phrase);
        } else if selected != 0
            || phrase != Phrase::FACTORY
            || self.parked(ch, instrument).is_some()
        {
            let bank = Parked::acquire(&mut self.parked[ch], instrument);
            bank.slot = selected;
            bank.phrases[usize::from(slot)] = phrase;
        }
    }
    pub(crate) fn slots(&self) -> [u8; 4] {
        self.tracks.each_ref().map(|t| t.slot)
    }
    pub(crate) fn slot(&self, ch: usize) -> u8 {
        self.tracks[ch].slot
    }
    pub(crate) fn bars(&self, ch: usize) -> u8 {
        self.tracks[ch].bars
    }
    pub(crate) fn voice(&self, ch: usize) -> usize {
        self.tracks[ch].voice
    }
    pub(crate) fn cursor(&self, ch: usize) -> u8 {
        self.tracks[ch].cursor
    }
    pub(crate) fn span(&self, ch: usize) -> Option<Span> {
        self.tracks[ch].span()
    }
    pub(crate) fn pitch(&self, ch: usize) -> u8 {
        self.target_note(ch)
            .map_or(self.tracks[ch].pitch, |n| n.number)
    }
    pub(crate) fn can_undo(&self, ch: usize) -> bool {
        self.undo[ch]
            .as_ref()
            .is_some_and(|u| u.slot == self.slot(ch))
    }
    pub(crate) fn can_paste(&self, ch: usize) -> bool {
        self.clipboard.as_ref().is_some_and(|c| {
            c.melodic == self.instrument(ch).is_melodic()
                && c.span.indices().all(|i| {
                    c.row[usize::from(i)]
                        .is_none_or(|cell| cell.len() <= self.instrument(ch).polyphony())
                })
        })
    }
    pub(crate) fn status(&self, ch: usize) -> &'static str {
        if self.message.is_empty() && !self.tools && self.cursor(ch) >= self.length(ch) {
            "PAST LOOP   SHIFT+3"
        } else {
            self.message
        }
    }
    pub(crate) fn notice(&mut self, message: &'static str) {
        self.confirm = None;
        self.message = message;
    }

    fn phrase(&self, ch: usize) -> &Phrase {
        self.score.get(ch, self.slot(ch))
    }
    fn pattern(&self, ch: usize) -> &Pattern {
        &self.phrase(ch).cells
    }
    pub(crate) fn length(&self, ch: usize) -> u8 {
        match self.phrase(ch).steps {
            0 => self.bars(ch) * BAR,
            steps => steps,
        }
    }
    pub(crate) fn turn_length(&mut self, ch: usize, delta: i8) {
        let steps = self
            .length(ch)
            .saturating_add_signed(delta)
            .clamp(1, self.bars(ch) * BAR);
        self.set_length(ch, steps);
    }
    fn set_length(&mut self, ch: usize, steps: u8) {
        self.end();
        self.replace(ch, *self.pattern(ch), steps);
        self.notice("LOOP LENGTH");
    }

    pub(crate) fn cell(&self, ch: usize, step: u8, voice: usize) -> Option<Cell> {
        let i = usize::from(step);
        let edit = self.pattern(ch)[i];
        let base = self.tracks[ch].factory[i];
        if self.instrument(ch).is_melodic() {
            let source = match edit.bass() {
                BassEdit::Inherit => base.bass(),
                other => other,
            };
            if let BassEdit::Play { note, gate, slide } = source {
                let [_, upper @ ..] = edit.voicing();
                return Some(Cell {
                    note,
                    upper,
                    literal: edit.has_chord(),
                    gate,
                    slide,
                });
            }
            None
        } else {
            let velocity = edit.drum(voice).or_else(|| base.drum(voice))?;
            (velocity != 0).then(|| Cell::strike(drum_note(self.model(ch), voice), velocity))
        }
    }

    fn current(&self, ch: usize) -> Option<Cell> {
        self.cell(ch, self.cursor(ch), self.voice(ch))
    }

    fn row(&self, ch: usize, voice: usize) -> Row {
        let first = self.tracks[ch].first();
        core::array::from_fn(|i| self.cell(ch, first + u8::try_from(i).expect("step"), voice))
    }

    fn put(edit: Edit, instrument: Instrument, voice: usize, cell: Option<Cell>) -> Edit {
        if instrument.is_melodic() {
            let Some(c) = cell else {
                return edit.with_bass(BassEdit::Rest);
            };
            let hit = edit.with_bass(BassEdit::Play {
                note: c.note,
                gate: c.gate,
                slide: c.slide,
            });
            if c.literal && instrument.is_polyphonic() {
                hit.with_voicing(c.voicing())
            } else {
                hit
            }
        } else {
            edit.with_drum(voice, Some(cell.map_or(0, |c| c.note.velocity)))
        }
    }

    fn commit(&mut self, ch: usize, after: Pattern) {
        self.replace(ch, after, self.length(ch));
    }

    fn replace(&mut self, ch: usize, cells: Pattern, steps: u8) {
        let after = Phrase {
            cells,
            steps: if steps == self.bars(ch) * BAR {
                0
            } else {
                steps
            },
        };
        let slot = self.slot(ch);
        if self.phrase(ch) != &after {
            if !self.changed {
                self.undo[ch] = Some(Undo {
                    slot,
                    before: *self.phrase(ch),
                });
            }
            self.changed = self.held.is_some() || self.take.is_some();
            self.score.replace(ch, slot, after);
        }
    }

    fn write(&mut self, ch: usize, step: u8, voice: usize, cell: Option<Cell>) {
        let mut next = *self.pattern(ch);
        let edit = &mut next[usize::from(step)];
        *edit = Self::put(*edit, self.instrument(ch), voice, cell);
        self.commit(ch, next);
    }

    fn change(&mut self, ch: usize, mut f: impl FnMut(&mut Cell)) {
        if self.take.is_some() && !self.taking_here(ch) {
            self.end();
        }
        // Turning against a limit still counts as editing a held hit.
        // Its release must never be misinterpreted as an erase gesture.
        self.erase_on_release = false;
        if let Some(mut cell) = self.current(ch) {
            let before = cell;
            f(&mut cell);
            if before != cell {
                self.write(ch, self.cursor(ch), self.voice(ch), Some(cell));
            }
        } else {
            self.notice("EMPTY STEP");
        }
    }

    fn edit_row(&mut self, ch: usize, f: impl FnOnce(Span, &mut Row)) {
        let first = self.tracks[ch].first();
        let voice = self.voice(ch);
        let before = self.row(ch, voice);
        let mut after = before;
        f(self.span(ch).unwrap_or(Span::BAR), &mut after);
        let mut next = *self.pattern(ch);
        for (i, cell) in after.into_iter().enumerate() {
            if cell != before[i] {
                let target = &mut next[usize::from(first) + i];
                *target = Self::put(*target, self.instrument(ch), voice, cell);
            }
        }
        self.commit(ch, next);
    }

    pub(crate) fn select(&mut self, ch: usize, slot: u8) {
        if usize::from(slot) < SLOTS && slot != self.slot(ch) {
            self.end();
            let model = self.model(ch);
            let t = &mut self.tracks[ch];
            *t = Track {
                voice: t.voice,
                pitch: t.pitch,
                ..Track::load(model, slot)
            };
        }
    }

    pub(crate) fn end(&mut self) {
        self.held = None;
        self.erase_on_release = false;
        self.changed = false;
        self.take = None;
        self.notice("");
    }

    pub(crate) fn channel_changed(&mut self) {
        self.end();
        self.selected_note = None;
        self.focus = Tool::Mark;
    }

    pub(crate) fn turn_step(&mut self, ch: usize, delta: i8) {
        self.end();
        if self.tools {
            let list = grid::tools(self.model(ch));
            let i = list.iter().position(|&t| t == self.focus).unwrap_or(0);
            self.focus = list[i
                .saturating_add_signed(isize::from(delta))
                .min(list.len() - 1)];
        } else {
            let t = &mut self.tracks[ch];
            let limit = t.bars * BAR - 1;
            let next = t.cursor.saturating_add_signed(delta);
            t.cursor = if t.anchor.is_some() {
                next.clamp(t.first(), t.first() + BAR - 1)
            } else {
                next.min(limit)
            };
        }
    }

    pub(crate) fn turn_bar(&mut self, ch: usize, delta: i8) {
        if self.editing_notes() {
            self.select_note(ch, delta);
            return;
        }
        let bar = (self.cursor(ch) / BAR)
            .saturating_add_signed(delta)
            .min(self.bars(ch) - 1);
        self.bar(ch, bar);
    }

    fn bar(&mut self, ch: usize, bar: u8) {
        self.end();
        let t = &mut self.tracks[ch];
        t.cursor = bar * BAR + t.cursor % BAR;
        t.anchor = None;
    }

    pub(crate) fn turn_b(&mut self, ch: usize, delta: i8) {
        if self.editing_notes() {
            self.tune_note(ch, delta);
        } else if self.instrument(ch).is_melodic() {
            self.notice("");
            if self.current(ch).is_some() {
                self.change(ch, |c| c.transpose(c.limit(delta)));
                self.tracks[ch].pitch = self.pitch(ch);
            } else {
                self.tracks[ch].pitch = self.pitch(ch).saturating_add_signed(delta).min(127);
            }
        } else {
            self.end();
            let voice = u8::try_from(self.voice(ch)).expect("kit voice");
            self.tracks[ch].voice = usize::from(voice.saturating_add_signed(delta).min(5));
        }
    }

    pub(crate) fn velocity(&mut self, ch: usize, delta: i8) {
        self.notice("");
        let selected = self.selected_note.map(|_| self.note_index(ch));
        self.change(ch, |c| c.adjust_velocity(selected, delta));
    }

    pub(crate) fn gate(&mut self, ch: usize, delta: i8) {
        self.notice("");
        if self.instrument(ch).is_melodic() {
            self.change(ch, |c| {
                c.gate = c.gate.saturating_add_signed(delta).clamp(1, 8);
                c.slide = false;
            });
        }
    }

    pub(crate) fn rotate(&mut self, ch: usize, delta: i8) {
        self.end();
        self.edit_row(ch, |span, row| span.rotate(row, delta));
        self.notice("ROTATED");
    }

    pub(crate) fn transpose(&mut self, ch: usize, delta: i8) {
        self.end();
        // Shift the whole phrase by the same interval. Clamping each pitch
        // independently would flatten intervals against the MIDI limits.
        self.edit_row(ch, |span, row| {
            let mut amount = delta;
            for i in span.indices() {
                if let Some(cell) = row[usize::from(i)] {
                    amount = cell.limit(amount);
                }
            }
            for i in span.indices() {
                if let Some(cell) = &mut row[usize::from(i)] {
                    cell.transpose(amount);
                }
            }
        });
        self.notice("TRANSPOSED");
    }

    pub(crate) fn toggle(&mut self, ch: usize, velocity: u8) {
        let voice = self.voice(ch);
        let hit = self.current(ch).is_some();
        let cell = if self.instrument(ch).is_melodic() {
            (!hit).then(|| Cell::strike(self.pitch(ch), velocity))
        } else {
            let note = Note {
                number: drum_note(self.model(ch), voice),
                velocity,
            };
            DrumEdit::toggle(hit, note)
                .hit()
                .map(|n| Cell::strike(n.number, n.velocity))
        };
        self.write(ch, self.cursor(ch), voice, cell);
    }

    /// Arm a tap on down, but don't erase a sounding hit until release.
    /// A held edit can then change its velocity without losing its gate.
    pub(crate) fn press(&mut self, ch: usize, step: u8, id: u8, velocity: u8, select: bool) {
        if let Some(old) = self.held {
            self.release(ch, old);
        }
        self.end();
        self.tools = false;
        let t = &mut self.tracks[ch];
        t.cursor = t.first() + step;
        if self.editing_notes() {
            self.selected_note = Some(0);
            return;
        }
        if !select {
            self.held = Some(id);
            self.erase_on_release = self.current(ch).is_some();
            if !self.erase_on_release {
                self.toggle(ch, velocity);
            }
        }
    }

    pub(crate) fn release(&mut self, ch: usize, id: u8) {
        if self.held == Some(id) {
            if self.erase_on_release {
                self.write(ch, self.cursor(ch), self.voice(ch), None);
            }
            self.end();
        }
    }

    pub(crate) fn drag(&mut self, ch: usize, delta: i32) -> bool {
        if self.held != Some(u8::MAX) || delta == 0 {
            return false;
        }
        self.velocity(
            ch,
            i8::try_from(delta.clamp(-127, 127)).expect("velocity delta"),
        );
        true
    }

    pub(crate) fn press_data(&mut self, ch: usize, shift: bool) {
        if self.tools {
            self.invoke(ch, self.focus, shift);
        } else if self.editing_notes() {
            self.toggle_note(ch);
        } else {
            self.end();
            self.toggle(ch, NORMAL);
        }
    }

    pub(crate) fn touch(&mut self, ch: usize, hit: Hit, shift: bool) {
        match hit {
            Hit::Record => self.toggle_record(),
            Hit::Bar(i) if shift => self.set_length(ch, (i + 1) * BAR),
            Hit::Bar(i) => self.bar(ch, i),
            Hit::Step { step, voice } => {
                if let Some(old) = self.held {
                    self.release(ch, old);
                }
                if let Some(v) = voice {
                    self.tracks[ch].voice = v;
                }
                self.press(ch, step, u8::MAX, NORMAL, shift);
            }
            Hit::Voice(v) => {
                self.end();
                self.tracks[ch].voice = v;
            }
            Hit::Tool(tool) => self.invoke(ch, tool, shift),
            Hit::Note(i) => self.touch_note(ch, i),
            Hit::RemoveNote => {
                if let Some(note) = self.target_note(ch) {
                    self.note_key(ch, note, true);
                }
            }
        }
    }

    pub(crate) fn enter(&mut self, ch: usize, note: Note, voice: usize, position: Option<u8>) {
        let cell = Cell::strike(note.number, note.velocity);
        let step = position.unwrap_or_else(|| self.cursor(ch));
        self.end();
        self.tools = false;
        self.selected_note = None;
        let length = self.length(ch);
        let t = &mut self.tracks[ch];
        if step >= t.bars * BAR || (step >= length && position.is_some()) {
            return;
        }
        t.voice = voice;
        t.pitch = cell.note.number;
        self.write(ch, step, voice, Some(cell));
        if position.is_none() {
            self.advance(ch);
        }
    }

    fn advance(&mut self, ch: usize) {
        let length = self.length(ch);
        let t = &mut self.tracks[ch];
        t.anchor = None;
        // Allow preparing later bars when deliberately beyond the loop.
        let end = if t.cursor < length {
            length
        } else {
            t.bars * BAR
        };
        t.cursor = (t.cursor + 1) % end;
    }

    pub(crate) fn toggle_record(&mut self) {
        self.end();
        self.selected_note = None;
        self.tools = false;
        self.recording = !self.recording;
    }

    pub(crate) fn tools(&mut self) {
        self.end();
        self.selected_note = None;
        self.tools = !self.tools;
    }

    pub(crate) fn tool(&mut self, ch: usize, action: Tool) {
        self.invoke(ch, action, false);
    }

    fn invoke(&mut self, ch: usize, action: Tool, shift: bool) {
        let confirmed = self.confirm == Some(action);
        if matches!(action, Tool::Accent | Tool::Slide) && self.taking_here(ch) {
            self.notice("");
        } else {
            self.end();
        }
        self.focus = action;
        if matches!(action, Tool::New | Tool::Reset) && !confirmed {
            self.confirm = Some(action);
            self.message = "PRESS AGAIN";
            return;
        }
        match action {
            Tool::Mark => {
                let t = &mut self.tracks[ch];
                t.anchor = t.anchor.is_none().then_some(t.cursor % BAR);
                self.tools = false;
            }
            Tool::Copy => {
                self.clipboard = Some(Clipboard {
                    melodic: self.instrument(ch).is_melodic(),
                    row: self.row(ch, self.voice(ch)),
                    span: self.span(ch).unwrap_or(Span::BAR),
                });
                self.tracks[ch].anchor = None;
                self.notice("COPIED");
            }
            Tool::Paste => {
                if let Some(clip) = &self.clipboard
                    && clip.melodic == self.instrument(ch).is_melodic()
                {
                    if !shift && !self.can_paste(ch) {
                        self.notice("TOO MANY NOTES");
                        return;
                    }
                    let dest = usize::from(self.cursor(ch) % BAR);
                    let span = clip.span;
                    let copied = clip.row;
                    let articulation = self.instrument(ch).is_melodic() && shift;
                    self.edit_row(ch, |_, row| {
                        for (i, src) in span.indices().enumerate() {
                            let Some(dst) = row.get_mut(dest + i) else {
                                break;
                            };
                            let Some(src) = copied[usize::from(src)] else {
                                continue;
                            };
                            if articulation {
                                if let Some(hit) = dst {
                                    hit.slide = src.slide;
                                    if (hit.note.velocity >= 100) != (src.note.velocity >= 100) {
                                        hit.accent(None);
                                    }
                                }
                            } else if dst.is_none() {
                                *dst = Some(src);
                            }
                        }
                    });
                    self.notice(if articulation {
                        "ACC + SLIDE"
                    } else {
                        "MIX PASTED"
                    });
                } else {
                    self.notice("COPY A ROW");
                }
            }
            Tool::Ramp => {
                let mut changed = false;
                self.edit_row(ch, |span, row| changed = ramp(span, row));
                self.notice(if changed { "RAMP" } else { "NEED TWO HITS" });
            }
            Tool::Undo if self.can_undo(ch) => {
                let undo = self.undo[ch].take().expect("undo available");
                self.score.replace(ch, undo.slot, undo.before);
                self.notice("UNDONE");
            }
            Tool::Undo => self.notice("NO UNDO"),
            Tool::Restore => {
                let mut after = *self.pattern(ch);
                let cell = &mut after[usize::from(self.cursor(ch))];
                *cell = if self.instrument(ch).is_melodic() {
                    Edit::INHERIT
                } else {
                    cell.with_drum(self.voice(ch), None)
                };
                self.commit(ch, after);
                self.notice("RESTORED");
            }
            Tool::Clear => {
                self.edit_row(ch, |span, row| {
                    for i in span.indices() {
                        row[usize::from(i)] = None;
                    }
                });
                self.notice("CLEARED");
            }
            Tool::Slide => self.change(ch, |c| c.slide = !c.slide),
            Tool::Accent => {
                let selected = self.selected_note.map(|_| self.note_index(ch));
                self.change(ch, |c| c.accent(selected));
            }
            Tool::Duplicate => {
                let dest = self.cursor(ch) / BAR + 1;
                if dest >= self.bars(ch) {
                    self.notice("LAST BAR");
                    return;
                }
                let mut after = *self.pattern(ch);
                let first = usize::from(dest * BAR);
                for voice in 0..if self.instrument(ch).is_melodic() {
                    1
                } else {
                    6
                } {
                    for (i, c) in self.row(ch, voice).into_iter().enumerate() {
                        after[first + i] =
                            Self::put(after[first + i], self.instrument(ch), voice, c);
                    }
                }
                self.replace(ch, after, self.length(ch).max((dest + 1) * BAR));
                self.bar(ch, dest);
                self.notice("DUPLICATED");
            }
            Tool::New | Tool::Reset => {
                let value = if action == Tool::Reset {
                    Edit::INHERIT
                } else if self.instrument(ch).is_melodic() {
                    Edit::SILENT_BASS
                } else {
                    Edit::SILENT_KIT
                };
                let length = if action == Tool::New {
                    BAR
                } else {
                    self.bars(ch) * BAR
                };
                self.replace(ch, [value; 64], length);
                self.bar(ch, 0);
                self.tracks[ch].cursor = 0;
                self.tools = false;
                self.notice(if action == Tool::New {
                    "NEW PATTERN"
                } else {
                    "FACTORY"
                });
            }
        }
    }

    pub(crate) fn rings(&self, ch: usize) -> [f32; 3] {
        let bars = self.bars(ch);
        let position = if self.tools {
            let list = grid::tools(self.model(ch));
            let i = list.iter().position(|&v| v == self.focus).unwrap_or(0);
            f32::from(u8::try_from(i).expect("tool"))
                / f32::from(u8::try_from(list.len() - 1).expect("tools"))
        } else {
            f32::from(self.cursor(ch)) / f32::from(bars * BAR - 1)
        };
        let second = if self.editing_notes() {
            let index = u8::try_from(self.note_index(ch)).expect("six notes");
            let max = u8::try_from(self.instrument(ch).polyphony() - 1).expect("six notes");
            f32::from(index) / f32::from(max)
        } else {
            f32::from(self.cursor(ch) / BAR) / f32::from((bars - 1).max(1))
        };
        [
            position,
            second,
            f32::from(self.target_note(ch).map_or(0, |n| n.velocity)) / 127.,
        ]
    }
}

/// Interpolate velocity between the first and last sounding cells. Distance
/// is measured in sixteenths, including intervening rests. For distance d
/// along a span of length n, the two endpoint weights are n-d and d. Adding
/// half the denominator before division rounds to the nearest MIDI velocity.
fn ramp(span: Span, row: &mut Row) -> bool {
    let mut hits = span.indices().filter(|&i| row[usize::from(i)].is_some());
    let (Some(first), Some(last)) = (hits.next(), hits.next_back()) else {
        return false;
    };
    let a = u16::from(row[usize::from(first)].expect("first hit").note.velocity);
    let b = u16::from(row[usize::from(last)].expect("last hit").note.velocity);
    let n = u16::from(last - first);
    for i in first + 1..last {
        if let Some(cell) = &mut row[usize::from(i)] {
            let d = u16::from(i - first);
            let velocity =
                u8::try_from(((n - d) * a + d * b + n / 2) / n).expect("weighted velocity");
            cell.set_velocity(None, velocity);
        }
    }
    true
}

#[cfg(test)]
mod tests;
