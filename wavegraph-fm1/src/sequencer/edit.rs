//! Session edits to individual sixteenths of the flash-backed clips.
mod capture;
mod drums;
mod phrase;
mod variation;
use super::{
    generate::{Packed, Preview},
    pattern::{BAR, Clip, SLOTS, Slot},
};
use crate::{
    instrument::{GuitarMode, Part},
    panel::{CHANNELS, Channel},
};
use core::sync::atomic::{AtomicU8, AtomicU16, Ordering};
pub(crate) use phrase::Entry;
pub(crate) use variation::BankAction;
use wavegraph_909::Voice;
use wavegraph_dsp::midi::{MidiMessage, Note};

pub(crate) use wavegraph_patterns::bank::Step;
use wavegraph_patterns::bank::{EDITED, GENERATED};
use wavegraph_sequencer::{TICKS_PER_STEP, drum::DrumEdit};

const VOICES: usize = 6;
const BARS: usize = 16;
const SHORT_GATE: u16 = 2;
const GATE: u16 = 6; // eighths of one sixteenth
// Valid saved overrides always carry EDITED. Reserve this unused mask in
// live SRAM so a complete removal can shadow the previous flash record.
const LIVE_FACTORY: u8 = GENERATED;
/// The array index is the four-bit bank ID in a saved bar. The organ
/// programs inherit bank 1. WaveEdit and the sampler keep their own edits
/// in banks 6 and 8/10. Polysynth and Guitar keep IDs 11 and 12, independent
/// of the instrument picker's order.
pub(super) const BANKS: [(Part, bool); wavegraph_patterns::bank::EDIT_BANK_COUNT] = [
    (Part::Mono, false),
    (Part::Wavetable, true),
    (Part::Bass, false),
    (Part::Tr909, false),
    (Part::Tr808, false),
    (Part::Supersaw, false),
    (Part::Wavetable, false),
    (Part::Fm, false),
    (Part::Sampler, false),
    (Part::Hoover, false),
    (Part::Sampler, true),
    (Part::Polysynth, false),
    (Part::Guitar, false),
];

pub(super) enum PadAction {
    Strike(Note),
    Toggle(u8),
    Erase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Address {
    pub(crate) house_m7: bool,
    pub(crate) channel: Channel,
    pub(crate) part: Part,
    pub(crate) slot: Slot,
    pub(crate) bar: u8,
    pub(crate) step: u8,
}

impl Address {
    pub(super) fn bank_part(self) -> u8 {
        Self::bank_id(self.part, self.house_m7)
    }

    fn bank_id(part: Part, house_m7: bool) -> u8 {
        // Build the inverse at compile time. The sequencer looks this up
        // at every step, including on a strip whose program just changed.
        const IDS: [[u8; 2]; Part::ALL.len()] = {
            let mut ids = [[0; 2]; Part::ALL.len()];
            let mut i = 0_u8;
            while (i as usize) < BANKS.len() {
                let (part, house) = BANKS[i as usize];
                if !house {
                    ids[part as usize] = [i; 2];
                }
                i = i.saturating_add(1);
            }
            i = 0;
            while (i as usize) < BANKS.len() {
                let (part, house) = BANKS[i as usize];
                ids[part as usize][house as usize] = i;
                i = i.saturating_add(1);
            }
            ids
        };
        IDS[part as usize][usize::from(house_m7)]
    }

    pub(super) fn bar_id(self) -> u16 {
        // The factory codec preserves the original nonzero, sorted edit IDs.
        (self.channel as u16) << 12
            | u16::from(self.bank_part()) << 8
            | u16::from(
                wavegraph_patterns::bank::bar_key(self.slot.index(), self.bar)
                    .expect("valid edit address"),
            )
    }
}

pub(super) fn drum_notes(part: Part) -> Option<[u8; 6]> {
    part.is_kit().then(|| Voice::ALL.map(|v| part.pad_note(v)))
}

pub(super) fn replaces(step: Step, part: Part, number: u8) -> bool {
    step.edited()
        && (!part.is_kit()
            || part
                .drum(number)
                .is_some_and(|v| step.drum_edit(v as usize).overrides_source()))
}

pub(crate) fn events(step: &Step, phase: u16) -> impl Iterator<Item = MidiMessage> + '_ {
    let count =
        if step.edited() && (phase == 0 || (matches!(phase, SHORT_GATE | GATE) && !step.tied())) {
            VOICES
        } else {
            0
        };
    step.lane_notes()
        .take(count)
        .filter(move |&(lane, _)| phase == 0 || step.short_gate(lane) == (phase == SHORT_GATE))
        .map(move |(_, note)| {
            if phase == 0 {
                MidiMessage::On(note)
            } else {
                MidiMessage::Off(note.number)
            }
        })
}

/// Pair releases with the factory strikes they belong to, even across a step boundary.
#[derive(Clone, Copy, Default)]
pub(crate) struct Suppressed(wavegraph_sequencer::clip::Suppressed);

impl Suppressed {
    pub(crate) const EMPTY: Self = Self(wavegraph_sequencer::clip::Suppressed::EMPTY);

    pub(crate) fn cut(&mut self, pitch: u8) {
        self.0.cut(pitch);
    }

    pub(crate) fn factory(&mut self, step: Step, part: Part, msg: MidiMessage, phase: u16) -> bool {
        let replace_on = matches!(msg, MidiMessage::On(n) if replaces(step, part, n.number));
        let protect_off = matches!(msg, MidiMessage::Off(n) if phase > 0
            && (phase <= GATE || step.tied())
            && step.edited()
            && step.notes().any(|note| note.number == n));
        self.0.permits(msg, replace_on, protect_off)
    }
}

struct Cell {
    // Zero reads through to flash. LIVE_FACTORY shadows a saved override.
    mask: AtomicU8,
    notes: [AtomicU16; VOICES],
}

impl Cell {
    const fn new() -> Self {
        Self {
            mask: AtomicU8::new(0),
            notes: [const { AtomicU16::new(0) }; VOICES],
        }
    }

    fn read(&self) -> Step {
        Step {
            mask: self.mask.load(Ordering::Acquire),
            notes: core::array::from_fn(|i| self.notes[i].load(Ordering::Relaxed)),
        }
    }

    fn install(&self, step: Step) {
        for (to, value) in self.notes.iter().zip(step.notes) {
            to.store(value, Ordering::Relaxed);
        }
        self.mask.store(step.mask, Ordering::Release);
    }

    fn set_generated(&self, part: Part, packed: Packed) {
        let step = Step::from_packed(packed.0, drum_notes(part));
        if part.is_kit() {
            for (cell, note) in self.notes.iter().zip(step.notes) {
                cell.store(note, Ordering::Relaxed);
            }
        } else {
            self.notes[0].store(step.notes[0], Ordering::Relaxed);
        }
        self.mask.store(step.mask, Ordering::Release);
    }
}

/// Guitar stores four pitches like the other chord instruments. Its Slide
/// setting plays and records a single line in that same bank.
pub(crate) fn polyphonic(part: Part, mode: GuitarMode) -> bool {
    part.is_polyphonic() && (part != Part::Guitar || mode == GuitarMode::Poly)
}

/// Work on a copy so an overdub that exceeds four pitches leaves the step intact.
fn melodic(step: &mut Step, poly: bool, note: Note, erase: bool) -> bool {
    if !poly {
        // Replacing a chord with a single strike also retires its other
        // pitches, even if Poly is selected again after this edit.
        *step = Step {
            mask: EDITED,
            ..Step::EMPTY
        };
        if !erase {
            step.mask |= 1;
            step.notes[0] = u16::from_le_bytes([note.number, note.velocity]);
        }
        return true;
    }
    let existing = (0..4).find(|&i| {
        step.mask & (1 << i) != 0 && step.notes[i].to_le_bytes()[0] & 127 == note.number
    });
    if erase {
        if step.edited() {
            if let Some(i) = existing {
                // Keep the articulation bits in the first word when removing the root.
                step.mask &= !(1 << i);
                if step.mask & 15 == 0 {
                    *step = Step {
                        mask: EDITED,
                        ..Step::EMPTY
                    };
                } else if i == 0 {
                    let next = step.mask.trailing_zeros() as usize;
                    step.notes[0] = step.notes[next] | (step.notes[0] & 0x8080);
                    step.mask = (step.mask & !(1 << next)) | 1;
                }
            }
        } else {
            step.mask = EDITED;
        }
        return true;
    }
    let Some(voice) = existing.or_else(|| (0..4).find(|&i| step.mask & (1 << i) == 0)) else {
        return false;
    };
    let tied = step.tied();
    step.notes[voice] = u16::from_le_bytes([note.number, note.velocity]);
    // Adding a pitch to a previously sliding step turns the destination
    // into a chord. Keep the outgoing tie but clear its incoming slide.
    step.notes[0] &= !0x8000;
    if tied {
        step.notes[0] |= 0x80;
    }
    step.mask |= EDITED | (1 << voice);
    true
}

struct Bar {
    id: AtomicU16,
    steps: [Cell; 16],
}

impl Bar {
    const fn new() -> Self {
        Self {
            id: AtomicU16::new(0),
            steps: [const { Cell::new() }; 16],
        }
    }
}

/// Keys struck during this take, paired by physical key even across octave changes.
/// Only the panel owns these. Playback reads the same bank as the step editor.
#[derive(Default)]
pub(crate) struct Recorder {
    pub(crate) at: Option<Address>,
    guitar_mode: GuitarMode,
    // A monophonic slide can uncover any earlier finger, even when
    // more than four keys went down. Each physical key appears once.
    held: heapless::Vec<(u8, Note), { fm1_controls::PianoKey::COUNT as usize }>,
    tied_from: Option<u8>,
}

impl Recorder {
    pub(crate) fn set_guitar_mode(&mut self, mode: GuitarMode) {
        if self.guitar_mode != mode && self.at.is_some_and(|at| at.part == Part::Guitar) {
            self.held.clear();
            self.tied_from = None;
        }
        self.guitar_mode = mode;
    }

    pub(crate) fn release(&mut self, key: u8) {
        self.held.retain(|&(k, _)| k != key);
        if self.held.is_empty() {
            self.tied_from = None;
        }
    }

    // A sixteenth stores one destination. Compare it with the previous
    // step, even when several taps replace one another in this step.
    // Coming back to the same pitch under a tie sustains the note.
    fn articulate(step: &mut Step, tied_from: Option<u8>) {
        step.mask |= GENERATED;
        if tied_from.is_some_and(|old| old != step.notes[0].to_le_bytes()[0] & 0x7f) {
            step.notes[0] |= 0x8000;
        }
    }

    /// A hold can cross a local bar line, never a loop wrap or a slot change.
    /// Only a new sixteenth does any bank work. Install the destination first
    /// so a full pool cannot leave a dangling tie on the source.
    pub(crate) fn advance(&mut self, edits: &Edits, at: Option<Address>) -> Option<bool> {
        let previous = core::mem::replace(&mut self.at, at)?;
        if at == Some(previous) {
            return None;
        }
        self.tied_from = None;
        let next = Address {
            step: previous.step.wrapping_add(1) & 15,
            bar: previous.bar.wrapping_add(u8::from(previous.step == 15)),
            ..previous
        };
        if at != Some(next) || self.held.is_empty() {
            self.held.clear();
            return None;
        }
        // This take owns the previous cell. Its first word carries the tie
        // for the chord, and only the pitches still down continue across it.
        let source = &edits.find(previous.bar_id())?.steps[usize::from(previous.step)];
        let mut destination = edits.committed_step(next);
        // For a sliding lead only the most recent finger sounds. If the
        // player lifted it, the next step returns to the key underneath.
        let poly = polyphonic(next.part, self.guitar_mode);
        let (sounding, tied_from) = if next.part.slides() && !poly {
            let old = source.notes[0].load(Ordering::Acquire).to_le_bytes()[0] & 0x7f;
            (core::slice::from_ref(self.held.last()?), Some(old))
        } else {
            (self.held.as_slice(), None)
        };
        if !sounding
            .iter()
            .all(|&(_, n)| melodic(&mut destination, poly, n, false))
        {
            self.held.clear();
            return Some(false);
        }
        Self::articulate(&mut destination, tied_from);
        if !edits.install(next, destination) {
            self.held.clear();
            return Some(false);
        }
        source.notes[0].fetch_or(0x80, Ordering::Release);
        self.tied_from = tied_from;
        Some(true)
    }

    pub(crate) fn strike(&mut self, edits: &Edits, key: u8, note: Note) -> bool {
        let Some(at) = self.at else { return false };
        if at.part.is_kit() {
            return edits.write(at, note, false);
        }
        let mut step = edits.committed_step(at);
        let poly = polyphonic(at.part, self.guitar_mode);
        if !melodic(&mut step, poly, note, false) {
            return false;
        }
        // An overlap replaces the continuation with a slide destination.
        // A separate strike overrides any incoming factory slide.
        Self::articulate(&mut step, self.tied_from);
        if !edits.install(at, step) {
            return false;
        }
        let slide = at.part.slides() && !poly;
        if !poly && !slide {
            self.held.clear();
        }
        self.held
            .retain(|&(k, n)| k != key && (slide || n.number != note.number));
        self.held.push((key, note)).is_ok()
    }
}

/// One panel writer, with independent audio and display readers in coherent SRAM.
/// A step is latched at its onset. The audio worker never waits on the panel.
pub(crate) struct Edits {
    saved: Option<&'static super::bank::SavedSteps>,
    // A loop end is a performance control. Keep one byte per clip outside
    // the edit pool so moving it never overwrites steps or consumes a bar.
    loops: [[[AtomicU8; SLOTS]; BANKS.len()]; CHANNELS],
    bars: [Bar; BARS],
    phrase: phrase::Phrase,
    // The 303 and drum editors are mutually exclusive. One checkpoint
    // covers both, keyed by channel, instrument, slot, and bar.
    before: Bar,
    pub(super) preview: Preview,
}

pub(super) static SAVED: super::bank::SavedSteps = super::bank::SavedSteps::new();
#[cfg(not(target_os = "none"))]
pub(crate) static EDITS: Edits = Edits::with_saved(&SAVED);
#[cfg(target_os = "none")]
pub(crate) static EDITS: LiveEdits = LiveEdits;
#[cfg(target_os = "none")]
pub(crate) struct LiveEdits;
#[cfg(target_os = "none")]
static LIVE: core::sync::atomic::AtomicPtr<Edits> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

#[cfg(target_os = "none")]
pub(super) fn init_live() {
    // Build the pool at boot so its reference to SAVED doesn't put a copy
    // of the entire edit bank in the flash image.
    static POOL: static_cell::StaticCell<Edits> = static_cell::StaticCell::new();
    let edits = POOL.init_with(|| Edits::with_saved(&SAVED));
    LIVE.store(edits, Ordering::Release);
}

#[cfg(target_os = "none")]
impl core::ops::Deref for LiveEdits {
    type Target = Edits;
    fn deref(&self) -> &Edits {
        let ptr = LIVE.load(Ordering::Acquire);
        assert!(!ptr.is_null(), "SEQ initialized");
        // SAFETY: init_live publishes one permanent pool with atomic interior state.
        unsafe { &*ptr }
    }
}

impl Edits {
    pub(crate) const fn new() -> Self {
        Self {
            saved: None,
            loops: [const { [const { [const { AtomicU8::new(0) }; SLOTS] }; BANKS.len()] };
                CHANNELS],
            preview: Preview::new(),
            bars: [const { Bar::new() }; BARS],
            phrase: phrase::Phrase::new(),
            before: Bar::new(),
        }
    }

    fn loop_end(&self, part: Part, channel: Channel, slot: Slot, house_m7: bool) -> &AtomicU8 {
        &self.loops[channel.index()][usize::from(Address::bank_id(part, house_m7))]
            [usize::from(slot.index())]
    }

    /// The factory span stays editable, including any steps after the loop.
    pub(crate) fn loop_steps(
        &self,
        part: Part,
        channel: Channel,
        slot: Slot,
        house_m7: bool,
    ) -> u8 {
        let steps = self
            .loop_end(part, channel, slot, house_m7)
            .load(Ordering::Relaxed);
        if steps == 0 {
            slot.factory_clip(part, channel, house_m7)
                .bars
                .saturating_mul(16)
        } else {
            steps
        }
    }

    /// Read once per sixteenth. A shorter limit selected behind the playhead
    /// takes effect at the very next step. Zero leaves the factory wrap alone.
    pub(super) fn loop_due(
        &self,
        part: Part,
        channel: Channel,
        bank: super::BankPosition,
        tick: u16,
    ) -> bool {
        let steps = self
            .loop_end(part, channel, bank.slot, bank.house_m7)
            .load(Ordering::Relaxed);
        steps != 0 && tick / TICKS_PER_STEP >= u16::from(steps)
    }

    pub(super) fn adjust_loop(
        &self,
        part: Part,
        channel: Channel,
        slot: Slot,
        house_m7: bool,
        delta: i8,
    ) -> bool {
        let cell = self.loop_end(part, channel, slot, house_m7);
        // The panel is the only writer and the byte is the complete setting.
        let full = slot
            .factory_clip(part, channel, house_m7)
            .bars
            .saturating_mul(16);
        let old = cell.load(Ordering::Relaxed);
        let current = if old == 0 { full } else { old };
        let next = current.saturating_add_signed(delta).clamp(1, full);
        if next == current {
            return false;
        }
        cell.store(if next == full { 0 } else { next }, Ordering::Relaxed);
        true
    }

    fn find(&self, id: u16) -> Option<&Bar> {
        self.bars
            .iter()
            .find(|bar| bar.id.load(Ordering::Acquire) == id)
    }

    pub(crate) fn step(&self, at: Address) -> Step {
        if let Some(packed) = self.preview.get(at) {
            return Step::from_packed(packed.0, drum_notes(at.part));
        }
        self.committed_step(at)
    }

    /// The roll and playback both read the first stored pitch in Slide.
    /// Switching back to Poly restores all four without a bank write.
    pub(crate) fn playing_step(&self, at: Address, mode: GuitarMode) -> Step {
        let mut step = self.step(at);
        if at.part == Part::Guitar && mode == GuitarMode::Slide {
            step.mask &= EDITED | GENERATED | 1;
        }
        step
    }

    /// An attack anywhere in the sixteenth, after applying per-voice overrides.
    pub(crate) fn has_hit(&self, clip: &Clip, at: Address, voice: Option<Voice>) -> bool {
        Self::step_has_hit(self.step(at), clip, at, voice)
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Four bars of sixteen steps fit in 512 ticks."
    )]
    fn step_has_hit(edit: Step, clip: &Clip, at: Address, voice: Option<Voice>) -> bool {
        if let Some(voice) = voice {
            match edit.drum_edit(voice as usize) {
                DrumEdit::Hit(_) => return true,
                DrumEdit::Erase => return false,
                DrumEdit::Inherit => (),
            }
        } else {
            if edit.notes().next().is_some() {
                return true;
            }
            if edit.edited() && !at.part.is_kit() {
                return false;
            }
        }
        let tick = u16::from(at.bar) * BAR + u16::from(at.step) * TICKS_PER_STEP;
        let start = clip.events.partition_point(|e| e.tick() < tick);
        clip.events[start..]
            .iter()
            .take_while(|e| e.tick() < tick + TICKS_PER_STEP)
            .any(|e| match e.message() {
                MidiMessage::On(n) => match voice {
                    Some(v) => at.part.drum(n.number) == Some(v),
                    None => !replaces(edit, at.part, n.number),
                },
                _ => false,
            })
    }

    pub(super) fn has_bar(&self, at: Address) -> bool {
        self.find(at.bar_id()).is_some() || self.saved.is_some_and(|saved| saved.has_bar(at))
    }

    pub(super) fn committed_step(&self, at: Address) -> Step {
        self.live_step(at)
            .unwrap_or_else(|| self.saved.map_or(Step::EMPTY, |s| s.step(at)))
    }

    fn live_step(&self, at: Address) -> Option<Step> {
        let id = at.bar_id();
        let bar = self.find(id)?;
        let step = bar.steps[usize::from(at.step)].read();
        if !step.edited() || bar.id.load(Ordering::Acquire) != id {
            return None;
        }
        Some(if step.mask == LIVE_FACTORY {
            Step::EMPTY
        } else {
            step
        })
    }

    fn forget_undo(&self) {
        self.before.id.store(0, Ordering::Relaxed);
    }

    // Keep raw live masks. A zero mask must read through to saved edits
    // again after undo, even when a gesture overwrote the entire row.
    fn remember_bar(&self, id: u16, bar: &Bar) {
        for (backup, cell) in self.before.steps.iter().zip(&bar.steps) {
            backup.install(cell.read());
        }
        self.before.id.store(id, Ordering::Relaxed);
    }

    fn undo_bar(&self, at: Address) -> bool {
        let id = at.bar_id();
        if id != self.before.id.load(Ordering::Relaxed) {
            return false;
        }
        let Some(bar) = self.find(id).or_else(|| self.find(0)) else {
            return false;
        };
        let mut live = false;
        for (cell, backup) in bar.steps.iter().zip(&self.before.steps) {
            let old = backup.read();
            live |= old.edited();
            cell.install(old);
        }
        bar.id.store(if live { id } else { 0 }, Ordering::Release);
        self.forget_undo();
        true
    }

    pub(crate) fn has_changes(&self) -> bool {
        self.bars
            .iter()
            .any(|bar| bar.id.load(Ordering::Acquire) != 0)
    }

    pub(super) fn saved(&self) {
        self.forget_undo();
        for bar in &self.bars {
            if bar.id.swap(0, Ordering::AcqRel) != 0 {
                for step in &bar.steps {
                    step.mask.store(0, Ordering::Release);
                }
            }
        }
    }

    pub(crate) fn write(&self, at: Address, note: Note, erase: bool) -> bool {
        self.write_in_mode(at, note, erase, GuitarMode::Slide)
    }

    pub(super) fn write_in_mode(
        &self,
        at: Address,
        note: Note,
        erase: bool,
        mode: GuitarMode,
    ) -> bool {
        if at.part.is_kit() {
            let Some(voice) = at.part.drum(note.number) else {
                return false;
            };
            let action = if erase {
                PadAction::Erase
            } else {
                PadAction::Strike(note)
            };
            self.forget_undo();
            return self.write_pad(at, voice, action).is_some();
        }
        let old = self.committed_step(at);
        let mut step = old;
        melodic(&mut step, polyphonic(at.part, mode), note, erase)
            && (old == step || self.install(at, step))
    }

    fn install(&self, at: Address, step: Step) -> bool {
        let id = at.bar_id();
        let Some(bar) = self.find(id).or_else(|| self.find(0)) else {
            return false;
        };
        bar.steps[usize::from(at.step)].install(step);
        bar.id.store(id, Ordering::Release);
        true
    }

    pub(super) fn write_pad(
        &self,
        at: Address,
        voice: Voice,
        action: PadAction,
    ) -> Option<DrumEdit> {
        let lane = voice as usize;
        let saved = self.saved.map_or(Step::EMPTY, |s| s.step(at));
        let mut step = self.live_step(at).unwrap_or(saved);
        let edit = match action {
            PadAction::Strike(note) => DrumEdit::Hit(note),
            PadAction::Toggle(velocity) => {
                let clip = at.slot.factory_clip(at.part, at.channel, false);
                let strike = Note {
                    number: at.part.pad_note(voice),
                    velocity,
                };
                DrumEdit::toggle(Self::step_has_hit(step, &clip, at, Some(voice)), strike)
            }
            PadAction::Erase if step.drum_edit(lane) == DrumEdit::Erase => DrumEdit::Inherit,
            PadAction::Erase => DrumEdit::Erase,
        };
        step.set_drum_edit(lane, edit);
        self.store_pad(at, step, saved).then_some(edit)
    }

    fn store_pad(&self, at: Address, mut step: Step, saved: Step) -> bool {
        if step == saved {
            self.revert_cell(at);
            return true;
        }
        if !step.edited() {
            step.mask = LIVE_FACTORY;
        }
        self.install(at, step)
    }

    pub(super) const fn with_saved(saved: &'static super::bank::SavedSteps) -> Self {
        Self {
            saved: Some(saved),
            ..Self::new()
        }
    }

    pub(crate) fn cancel_preview(&self) {
        self.preview.clear();
    }

    /// The published preview remains audible until every bar is installed. A full pool
    /// leaves both the previous edits and the audition intact.
    pub(crate) fn keep(&self, at: Address, bars: u8) -> bool {
        let Some(bank) = self.preview.current(at) else {
            return false;
        };
        let mut targets = [None; 4];
        let mut free = self
            .bars
            .iter()
            .filter(|b| b.id.load(Ordering::Relaxed) == 0);
        let bars = (0..bars).zip(bank.as_chunks::<16>().0);
        for ((bar, steps), target) in bars.clone().zip(&mut targets) {
            if steps
                .iter()
                .any(|s| Packed(s.load(Ordering::Relaxed)).replacement().is_some())
            {
                *target = self
                    .find(Address { bar, ..at }.bar_id())
                    .or_else(|| free.next());
                if target.is_none() {
                    return false;
                }
            }
        }
        self.forget_undo();
        for ((bar, steps), target) in bars.zip(targets) {
            let Some(target) = target else { continue };
            for (cell, packed) in target.steps.iter().zip(steps) {
                if let Some(note) = Packed(packed.load(Ordering::Relaxed)).replacement() {
                    cell.set_generated(at.part, note);
                }
            }
            target
                .id
                .store(Address { bar, ..at }.bar_id(), Ordering::Release);
        }
        self.preview.clear();
        true
    }

    pub(crate) fn restore(&self, at: Address) -> bool {
        if at.part.is_kit() {
            self.forget_undo();
        }
        self.revert_cell(at)
    }

    fn revert_cell(&self, at: Address) -> bool {
        if let Some(bar) = self.find(at.bar_id()) {
            let previous = bar.steps[usize::from(at.step)]
                .mask
                .swap(0, Ordering::AcqRel);
            if bar
                .steps
                .iter()
                .all(|step| step.mask.load(Ordering::Relaxed) == 0)
            {
                bar.id.store(0, Ordering::Release);
            }
            return previous != 0;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(part: Part) -> Address {
        Address {
            house_m7: false,
            channel: Channel::One,
            part,
            slot: Slot::FIRST,
            bar: 0,
            step: 15,
        }
    }

    #[test]
    fn chords_restrike_erase_and_replace_by_pitch() {
        let pool = Edits::new();
        let at = at(Part::Polysynth);
        let note = |number, velocity| Note { number, velocity };
        for pitch in [60, 64, 67, 71] {
            assert!(pool.write(at, note(pitch, 65), false));
        }
        assert!(!pool.write(at, note(72, 70), false));
        assert!(pool.write(at, note(64, 103), false));
        assert_eq!(pool.step(at).notes().count(), 4);
        assert!(pool.step(at).notes().any(|n| n == note(64, 103)));
        assert!(pool.write(at, note(64, 127), true));
        assert!(pool.write(at, note(67, 120), false));
        assert_eq!(pool.step(at).notes().count(), 3);
        assert!(pool.write(at, note(63, 90), false));
        assert!(pool.write(at, note(60, 127), true));
        assert!(pool.write(at, note(60, 127), true));
        assert_eq!(
            pool.step(at).notes().collect::<Vec<_>>(),
            [note(63, 90), note(67, 120), note(71, 65)]
        );
        for pitch in [63, 67, 71] {
            assert!(pool.write(at, note(pitch, 127), true));
        }
        assert!(pool.has_changes());
        assert!(pool.step(at).edited());
        assert_eq!(pool.step(at).notes().count(), 0);
        pool.restore(at);
        assert!(!pool.step(at).edited());
        assert!(!pool.has_changes());
    }

    #[test]
    fn guitar_step_edits_replace_a_slide_with_a_chord_and_back() {
        let pool = Edits::new();
        let mut rec = Recorder::default();
        let first = at(Part::Guitar);
        let next = Address {
            bar: 1,
            step: 0,
            ..first
        };
        let note = |number| Note {
            number,
            velocity: 85,
        };
        rec.advance(&pool, Some(first));
        assert!(rec.strike(&pool, 60, note(60)));
        assert_eq!(rec.advance(&pool, Some(next)), Some(true));
        assert!(rec.strike(&pool, 67, note(67)));
        assert_eq!(pool.step(next).slide(), Some(true));

        // Overdub B on the original G destination. A polyphonic step
        // must pick both notes, even after a previously recorded slide.
        rec.set_guitar_mode(GuitarMode::Poly);
        assert!(rec.held.is_empty());
        assert!(pool.write_in_mode(next, note(71), false, GuitarMode::Poly));
        assert_eq!(pool.step(next).slide(), Some(false));
        assert_eq!(
            pool.step(next).notes().collect::<Vec<_>>(),
            [note(67), note(71)]
        );
        assert!(pool.write_in_mode(next, note(67), true, GuitarMode::Poly));
        assert_eq!(pool.step(next).notes().next(), Some(note(71)));
        assert!(pool.write_in_mode(next, note(76), false, GuitarMode::Poly));
        assert!(pool.write_in_mode(next, note(60), false, GuitarMode::Slide));
        assert_eq!(pool.step(next).notes().collect::<Vec<_>>(), [note(60)]);
    }

    #[test]
    fn rec_tracks_the_local_bar_and_drops_holds_on_a_cut_or_disarm() {
        let edits = Edits::new();
        let mut rec = Recorder::default();
        let note = Note {
            number: 41,
            velocity: 109,
        };
        let last = at(Part::Bass);
        let first = Address {
            step: 0,
            bar: 1,
            ..last
        };
        assert_eq!(rec.advance(&edits, Some(last)), None);
        assert!(rec.strike(&edits, 53, note));
        assert_eq!(rec.advance(&edits, Some(last)), None);
        assert_eq!(rec.advance(&edits, Some(first)), Some(true));
        assert!(edits.step(last).tied());
        assert_eq!(edits.step(first).notes().next(), Some(note));
        for cut in [
            Some(Address {
                step: 1,
                slot: Slot::at(1),
                ..first
            }),
            Some(Address {
                step: 1,
                channel: Channel::Two,
                ..first
            }),
            Some(Address {
                step: 0,
                bar: 0,
                ..last
            }),
            None,
        ] {
            rec.advance(&edits, Some(first));
            assert!(rec.strike(&edits, 53, note));
            assert_eq!(rec.advance(&edits, cut), None);
            assert!(rec.held.is_empty());
            assert!(!edits.step(first).tied());
        }
    }

    #[test]
    fn rec_rejects_an_overfull_chord_without_a_partial_tie() {
        let edits = Edits::new();
        let mut rec = Recorder::default();
        let note = |number| Note {
            number,
            velocity: 84,
        };
        let first = Address {
            step: 0,
            ..at(Part::Polysynth)
        };
        let next = Address { step: 1, ..first };
        for pitch in [65, 69, 73] {
            assert!(edits.write(next, note(pitch), false));
        }
        let original = edits.step(next);
        rec.advance(&edits, Some(first));
        for key in [54, 56] {
            assert!(rec.strike(&edits, key, note(key)));
        }
        assert_eq!(rec.advance(&edits, Some(next)), Some(false));
        assert!(!edits.step(first).tied());
        assert_eq!(edits.step(next), original);
    }

    #[test]
    fn full_pool_keeps_existing_edits_and_restoring_a_bar_reclaims_it() {
        let pool = Edits::new();
        let note = Note {
            number: 67,
            velocity: 90,
        };
        let base = at(Part::Mono);
        for channel in Channel::ALL {
            for bar in 0..4 {
                assert!(pool.write(
                    Address {
                        house_m7: false,
                        channel,
                        bar,
                        ..base
                    },
                    note,
                    false
                ));
            }
        }
        let other = Address {
            house_m7: false,
            part: Part::Bass,
            ..base
        };
        assert!(!pool.write(other, note, false));
        assert_eq!(pool.step(base).notes().next(), Some(note));
        pool.restore(base);
        assert!(pool.write(other, note, false));
        for different in [
            base,
            Address {
                slot: Slot::KEYS[1].1,
                ..other
            },
            Address { step: 14, ..other },
        ] {
            assert!(!pool.step(different).edited());
        }
    }
}
