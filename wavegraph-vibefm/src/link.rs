//! Coherent block-boundary control snapshots and audio metering.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Snapshot values are bounded MIDI bytes, faders, and four rack channels"
)]
use crate::{
    controls::Controls,
    edit::{INITIAL, Score, Versions},
    output::{DISCONNECTED, Port},
    panel::drums::DrumPanel,
    rack::Rack,
};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use wavegraph_303::{FactoryPreset, Message, Parameter, Program};
use wavegraph_core::midi::Note;
use wavegraph_sequencer::{Shuffle, Transport, track::NoteRoute};

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Bass {
    pub(crate) preset: u8,
    pub(crate) program: Program,
    pub(crate) edited: u16,
    edit_generation: [u32; Parameter::ALL.len()],
    recall: u32,
}

impl Bass {
    pub(crate) fn new(preset: u8) -> Self {
        let program = Program::from(FactoryPreset::ALL[usize::from(preset)]);
        Self {
            preset,
            program,
            edited: 0,
            edit_generation: [0; Parameter::ALL.len()],
            recall: 0,
        }
    }
    pub(crate) fn recall(&mut self, preset: u8) {
        self.preset = preset;
        self.program = Program::from(FactoryPreset::ALL[usize::from(preset)]);
        self.edited = 0;
        self.recall = self.recall.wrapping_add(1);
    }
    pub(crate) fn set(&mut self, p: Parameter, value: u8) {
        self.set_message(p.message(value));
    }

    pub(crate) fn set_message(&mut self, message: Message) {
        if let Some(p) = Parameter::from_message(message) {
            self.program.set(message);
            let i = p as usize;
            self.edited |= 1 << i;
            self.edit_generation[i] = self.edit_generation[i].wrapping_add(1);
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct LiveGate {
    pub(crate) note: Option<Note>,
    pub(crate) phrase: u16,
    pub(crate) silence: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Settings {
    pub(crate) revision: u32,
    pub(crate) note_route: NoteRoute<u8>,
    pub(crate) bass: [Bass; 2],
    pub(crate) levels: [u8; 4],
    pub(crate) muted: [bool; 4],
    pub(crate) kits: [DrumPanel; 2],
    pub(crate) transport: Transport,
    pub(crate) panic: u32,
    pub(crate) notes: [LiveGate; 2],
    // Retrigger counters preserve simultaneous strikes on different voices.
    pub(crate) hits: [[(u8, u8); 6]; 2],
}
impl Settings {
    pub(crate) fn new() -> Self {
        Self {
            bass: [Bass::new(0), Bass::new(1)],
            revision: 0,
            note_route: DISCONNECTED,
            levels: [127; 4],
            muted: [false; 4],
            kits: [DrumPanel::initial(2), DrumPanel::initial(3)],
            transport: Transport::INITIAL,
            panic: 0,
            notes: [LiveGate::default(); 2],
            hits: [[(0, 0); 6]; 2],
        }
    }
    pub(crate) fn apply(&self, before: &Self, rack: &mut Rack<impl Port>) {
        let rerouted = self.note_route != before.note_route;
        if rerouted {
            rack.output.disconnect();
        }
        let stopped = self.panic != before.panic;
        if stopped {
            rack.stop();
        }
        rack.sequence.transport(self.transport);
        for (ch, (&level, &mute)) in self.levels.iter().zip(&self.muted).enumerate() {
            if (level, mute) != (before.levels[ch], before.muted[ch]) {
                let gain = u8::try_from((u16::from(level) * 128 + 63) / 127).expect("unity gain");
                rack.gain(ch, if mute { 0 } else { gain });
            }
        }
        for (ch, bass) in self.bass.iter().enumerate() {
            let old = before.bass[ch];
            let recalled = bass.recall != old.recall;
            if recalled {
                // Recall preserves ownership. A gesture followed by recall can
                // be coalesced into this one publication. Claim those controls
                // before loading the exact preset, even if the final program
                // no longer contains the intermediate edit.
                for p in Parameter::ALL {
                    let i = p as usize;
                    if bass.edit_generation[i] != old.edit_generation[i]
                        && bass.edited & (1 << i) == 0
                    {
                        rack.bass_message(ch, bass.program.message(p));
                    }
                }
                rack.bass_preset(ch, FactoryPreset::ALL[usize::from(bass.preset)]);
            }
            for p in Parameter::ALL {
                let i = p as usize;
                if bass.edited & (1 << i) != 0
                    && (recalled || bass.edit_generation[i] != old.edit_generation[i])
                {
                    rack.bass_message(ch, bass.program.message(p));
                }
            }
            let gate = self.notes[ch];
            let previous = before.notes[ch];
            if gate != previous || stopped {
                if let Some(note) = gate.note {
                    let slide =
                        !stopped && previous.note.is_some() && previous.phrase == gate.phrase;
                    rack.live_note(ch, note.number, note.velocity, slide);
                } else if let Some(note) = previous.note {
                    rack.release(ch, note.number, gate.silence);
                }
            }
        }
        for (i, kit) in self.kits.iter().enumerate() {
            let ch = i + 2;
            if kit.shape != before.kits[i].shape {
                let [a, b, c, _] = kit.shape;
                if i == 0 {
                    rack.drum808_controls(wavegraph_808::Controls::from_knobs(kit.shape));
                } else {
                    rack.drum909_decay([a, b, c]);
                }
            }
            for (v, &level) in kit.levels.iter().enumerate() {
                if level != before.kits[i].levels[v] {
                    rack.drum_gain(ch, v, level);
                }
                let (count, velocity) = self.hits[i][v];
                if count != before.hits[i][v].0 && velocity != 0 {
                    rack.live_note(ch, drum_note(ch, v), velocity, false);
                }
            }
        }
        // A newly attached port starts with the note that survives this
        // snapshot, including a live key held before the port was connected.
        if rerouted {
            rack.attach(self.note_route);
        }
    }
}

pub(crate) fn drum_note(channel: usize, voice: usize) -> u8 {
    if channel == 2 {
        wavegraph_808::Voice::ALL[voice].midi_note()
    } else {
        wavegraph_909::Voice::ALL[voice].midi_note()
    }
}

struct Snapshot {
    settings: Settings,
    selected: [u8; 4],
    score: Score,
    shuffle: Shuffle,
}

/// Three snapshots allow a producer to replace a pending state even when the
/// consumer is suspended. Each slot has exactly one owner. A swap releases the
/// caller's previous slot and acquires the one previously in the middle.
pub(crate) struct Snapshots {
    slots: [core::cell::UnsafeCell<Snapshot>; 3],
    middle: core::sync::atomic::AtomicUsize,
}
impl Snapshots {
    pub(crate) fn new() -> Self {
        Self {
            slots: core::array::from_fn(|_| {
                core::cell::UnsafeCell::new(Snapshot {
                    settings: Settings::new(),
                    selected: [0; 4],
                    score: Score::EMPTY,
                    shuffle: Shuffle::default(),
                })
            }),
            middle: core::sync::atomic::AtomicUsize::new(1),
        }
    }
    pub(crate) fn split(&mut self) -> (Writer<'_>, Reader<'_>) {
        // Re-splitting after a previous pair was dropped starts a fresh session.
        self.middle.store(1, Relaxed);
        for slot in &mut self.slots {
            slot.get_mut().score = Score::EMPTY;
        }
        (
            Writer {
                shared: self,
                slot: 0,
            },
            Reader {
                shared: self,
                slot: 2,
                applied: INITIAL,
            },
        )
    }
}
// SAFETY: split requires exclusive access; there is only one writer and one
// reader. Neither accesses the middle slot until its acquire/release exchange.
unsafe impl Sync for Snapshots {}
const NEW: usize = 4;
pub(crate) struct Writer<'a> {
    shared: &'a Snapshots,
    slot: usize,
}
pub(crate) struct Reader<'a> {
    shared: &'a Snapshots,
    slot: usize,
    applied: Versions,
}
impl Writer<'_> {
    pub(crate) fn publish(&mut self, controls: &Controls) {
        // SAFETY: only this endpoint owns its slot until the exchange.
        let target = unsafe { &mut *self.shared.slots[self.slot].get() };
        target.settings = controls.settings;
        target.selected = controls.patterns.slots();
        target.shuffle = controls.patterns.shuffle;
        target.score.sync_from(&controls.patterns.score);
        self.slot = self
            .shared
            .middle
            .swap(self.slot | NEW, core::sync::atomic::Ordering::AcqRel)
            & !NEW;
    }
}
impl Reader<'_> {
    pub(crate) fn receive(&mut self, rack: &mut Rack<impl Port>) -> Option<&Settings> {
        if self.shared.middle.load(Relaxed) & NEW == 0 {
            return None;
        }
        self.slot = self
            .shared
            .middle
            .swap(self.slot, core::sync::atomic::Ordering::AcqRel)
            & !NEW;
        // SAFETY: the reader owns this slot until the next mutable borrow.
        let snapshot = unsafe { &*self.shared.slots[self.slot].get() };
        rack.sequence.set_shuffle(snapshot.shuffle);
        for (ch, slot) in snapshot.selected.into_iter().enumerate() {
            rack.sequence.select(ch, slot);
        }
        snapshot
            .score
            .changed(&mut self.applied, |ch, slot, phrase| {
                rack.sequence.set_pattern(ch, slot, &phrase.cells);
                rack.sequence.set_length(ch, slot, phrase.steps);
            });
        Some(&snapshot.settings)
    }
}
pub(crate) struct Meters {
    peaks: [AtomicU32; 4],
    pub(crate) active: AtomicU32,
    // Each playhead carries the sounding slot, even before the audio thread
    // has received a newly selected one from the UI.
    steps: [AtomicU32; 4],
}
impl Meters {
    pub(crate) const fn new() -> Self {
        Self {
            peaks: [const { AtomicU32::new(0) }; 4],
            active: AtomicU32::new(0),
            steps: [const { AtomicU32::new(u32::MAX) }; 4],
        }
    }
    pub(crate) fn publish(&self, rack: &Rack<impl Port>, peaks: [u8; 4]) {
        for (meter, level) in self.peaks.iter().zip(peaks) {
            meter.fetch_max(u32::from(level), Relaxed);
        }
        let [a, b] = rack.active_drums();
        self.active.store(u32::from_le_bytes([a, b, 0, 0]), Relaxed);
        for (i, meter) in self.steps.iter().enumerate() {
            let (slot, step) = rack.sequence.position(i).unwrap_or((255, 255));
            let [lo, hi, ..] = rack.sequence.generation().to_le_bytes();
            meter.store(u32::from_le_bytes([slot, step, lo, hi]), Relaxed);
        }
    }
    pub(crate) fn clear(&self) {
        self.take_peaks();
        self.active.store(0, Relaxed);
        for step in &self.steps {
            step.store(u32::MAX, Relaxed);
        }
    }
    /// A stopped/started transport can still have a previous block on
    /// display. Only use playheads from the current run.
    pub(crate) fn position(&self, channel: usize, transport: Transport) -> Option<(u8, u8)> {
        let [slot, step, lo, hi] = self.steps[channel].load(Relaxed).to_le_bytes();
        let [a, b, ..] = transport.generation.to_le_bytes();
        (transport.playing() && (lo, hi) == (a, b) && step < 64).then_some((slot, step))
    }
    pub(crate) fn record_step(
        &self,
        channel: usize,
        transport: Transport,
        wanted: u8,
    ) -> Option<u8> {
        let (slot, step) = self.position(channel, transport)?;
        (slot == wanted).then_some(step)
    }
    pub(crate) fn take_peaks(&self) -> [u8; 4] {
        core::array::from_fn(|i| self.peaks[i].swap(0, Relaxed).to_le_bytes()[0])
    }
}

#[cfg(test)]
mod tests;
