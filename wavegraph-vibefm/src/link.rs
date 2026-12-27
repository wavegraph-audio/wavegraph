//! Coherent block-boundary control snapshots and audio metering.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Snapshot values are bounded MIDI bytes, faders, and four rack channels"
)]
use crate::{
    controls::{Controls, Page},
    edit::{INITIAL, Score, Versions},
    instrument::{Assignment, Instrument},
    output::{DISCONNECTED, Port},
    panel::drums::DrumPanel,
    poly::{Chord, Keys, VOICES},
    rack::Rack,
    supersaw::Patch as SawPatch,
    synth::Patch,
};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use wavegraph_303::{FactoryPreset, Message, Parameter, Program};
use wavegraph_core::midi::Note;
use wavegraph_guitar::Params as GuitarPatch;
use wavegraph_hoover::Patch as HooverPatch;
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
    pub(crate) bass: [Bass; 4],
    pub(crate) synth: [Patch; 4],
    pub(crate) poly: [Patch; 4],
    pub(crate) hoover: [HooverPatch; 4],
    pub(crate) guitar: [GuitarPatch; 4],
    pub(crate) supersaw: [SawPatch; 4],
    pub(crate) keys: [Keys; 4],
    pub(crate) chord: [Chord; 4],
    // The channel entering literal pitches. Publishing an edit must not
    // overwrite the one-key shape selected on the sound panel.
    literal_keys: Option<usize>,
    pub(crate) levels: [u8; 4],
    pub(crate) muted: [bool; 4],
    pub(crate) performance: crate::performance::Performance,
    pub(crate) kits: [DrumPanel; 4],
    pub(crate) transport: Transport,
    pub(crate) panic: u32,
    pub(crate) notes: [LiveGate; 4],
    // Retrigger counters preserve simultaneous strikes on different voices.
    pub(crate) hits: [[(u8, u8); 6]; 4],
}
impl Settings {
    pub(crate) fn new() -> Self {
        Self {
            bass: core::array::from_fn(|ch| {
                Bass::new(u8::try_from(Instrument::Tb303.model(ch)).expect("bass preset"))
            }),
            synth: [Patch::initial(); 4],
            poly: [Patch::poly(); 4],
            hoover: [HooverPatch::DOMINATOR; 4],
            guitar: [GuitarPatch::NINE_PM; 4],
            supersaw: [SawPatch::INITIAL; 4],
            keys: [[None; VOICES]; 4],
            chord: [Chord::Off; 4],
            literal_keys: None,
            revision: 0,
            note_route: DISCONNECTED,
            levels: [127; 4],
            muted: [false; 4],
            performance: crate::performance::Performance::new(),
            kits: [
                DrumPanel::initial(2),
                DrumPanel::initial(2),
                DrumPanel::initial(2),
                DrumPanel::initial(3),
            ],
            transport: Transport::INITIAL,
            panic: 0,
            notes: [LiveGate::default(); 4],
            hits: [[(0, 0); 6]; 4],
        }
    }
    pub(crate) fn apply(&self, before: &Self, rack: &mut Rack<impl Port>) {
        // A reassignment can disconnect a route and reselect the same
        // strip before the next callback. Compare to the actual output.
        let rerouted = self.note_route != rack.output.route;
        if rerouted {
            rack.output.disconnect();
        }
        let stopped = self.panic != before.panic;
        if stopped {
            rack.stop();
        }
        rack.sequence.transport(self.transport);
        rack.effects
            .update(self.performance, self.transport.bpm, &mut rack.mixer);
        for (ch, (&level, &mute)) in self.levels.iter().zip(&self.muted).enumerate() {
            if (level, mute) != (before.levels[ch], before.muted[ch])
                || self.performance.solo != before.performance.solo
            {
                let mute = mute || self.performance.solo.is_some_and(|solo| ch != solo);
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
            // A last knob edit can share a snapshot with a switch away.
            // Keep it on the parked instrument, but never send it live keys.
            if self.synth[ch] != before.synth[ch] {
                rack.set_synth(ch, self.synth[ch]);
            }
            if self.poly[ch] != before.poly[ch] {
                rack.set_poly(ch, self.poly[ch]);
            }
            if self.hoover[ch] != before.hoover[ch] {
                rack.set_hoover(ch, self.hoover[ch]);
            }
            if self.guitar[ch] != before.guitar[ch] {
                rack.set_guitar(ch, self.guitar[ch]);
            }
            if self.supersaw[ch] != before.supersaw[ch] {
                rack.set_supersaw(ch, self.supersaw[ch]);
            }
            let instrument = rack.sequence.instrument(ch);
            if !instrument.is_melodic() {
                continue;
            }
            let gate = self.notes[ch];
            let previous = before.notes[ch];
            // Chord entry and recording audition the literal keys, even if
            // the selected channel has a live arpeggio latched.
            let config = if self.literal_keys == Some(ch) {
                None
            } else {
                self.performance.arp(ch)
            };
            let (active, returned) = rack.sync_arp(
                ch,
                self.keys[ch],
                config,
                self.transport.bpm,
                self.performance.reset[ch] != before.performance.reset[ch],
                gate.silence,
            );
            if active {
                continue;
            }
            let slide =
                !returned && !stopped && previous.note.is_some() && previous.phrase == gate.phrase;
            if instrument.is_polyphonic() {
                // The most recent key alone cannot reveal a lower key-up,
                // a new chord shape, or a retrigger on another voice.
                // During entry audition exactly the notes to be stored.
                // Reinstall the shape before the last key-up restores the
                // underlying clip, even if NOTES or REC is still active.
                let shape = if self.literal_keys == Some(ch) && self.keys[ch][0].is_some() {
                    Chord::Off
                } else {
                    self.chord[ch]
                };
                rack.poly_keys(ch, self.keys[ch], shape, slide, gate.silence);
            } else if gate != previous || stopped || returned {
                if let Some(note) = gate.note {
                    rack.live_note(ch, note.number, note.velocity, slide);
                } else if let Some(note) = previous.note {
                    rack.release(ch, note.number, gate.silence);
                }
            }
        }
        for (ch, kit) in self.kits.iter().enumerate() {
            let instrument = rack.sequence.instrument(ch);
            if instrument.is_melodic() {
                continue;
            }
            apply_kit(rack, ch, kit, Some(&before.kits[ch]));
            for v in 0..kit.levels.len() {
                let (count, velocity) = self.hits[ch][v];
                if count != before.hits[ch][v].0 && velocity != 0 {
                    rack.live_note(ch, drum_note(instrument.model(ch), v), velocity, false);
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

fn apply_kit(rack: &mut Rack<impl Port>, ch: usize, kit: &DrumPanel, previous: Option<&DrumPanel>) {
    if previous.is_none_or(|p| p.shape != kit.shape) {
        let [a, b, c, _] = kit.shape;
        if rack.sequence.instrument(ch) == Instrument::Tr808 {
            rack.drum808_controls(ch, wavegraph_808::Controls::from_knobs(kit.shape));
        } else {
            rack.drum909_decay(ch, [a, b, c]);
        }
    }
    for (v, &level) in kit.levels.iter().enumerate() {
        if previous.is_none_or(|p| p.levels[v] != level) {
            rack.drum_gain(ch, v, level);
        }
    }
}

pub(crate) fn drum_note(model: usize, voice: usize) -> u8 {
    if model == 2 {
        wavegraph_808::Voice::ALL[voice].midi_note()
    } else {
        wavegraph_909::Voice::ALL[voice].midi_note()
    }
}

struct Snapshot {
    assignments: [Assignment; 4],
    settings: Settings,
    selected: [u8; 4],
    score: Score,
    shuffle: Shuffle,
}

// The debug harness can otherwise stage three scores in array::from_fn
// while its caller already owns a complete rack and the control banks.
#[cfg(test)]
extern crate alloc;
#[cfg(test)]
type Slot = alloc::boxed::Box<core::cell::UnsafeCell<Snapshot>>;
#[cfg(not(test))]
type Slot = core::cell::UnsafeCell<Snapshot>;

/// Three snapshots allow a producer to replace a pending state even when the
/// consumer is suspended. Each slot has exactly one owner. A swap releases the
/// caller's previous slot and acquires the one previously in the middle.
pub(crate) struct Snapshots {
    slots: [Slot; 3],
    middle: core::sync::atomic::AtomicUsize,
}
impl Snapshots {
    pub(crate) fn new() -> Self {
        Self {
            slots: core::array::from_fn(|_| {
                let slot = core::cell::UnsafeCell::new(Snapshot {
                    assignments: Assignment::initial(),
                    settings: Settings::new(),
                    selected: [0; 4],
                    score: Score::EMPTY,
                    shuffle: Shuffle::default(),
                });
                #[cfg(test)]
                {
                    alloc::boxed::Box::new(slot)
                }
                #[cfg(not(test))]
                {
                    slot
                }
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
                assignments: Assignment::initial(),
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
    assignments: [Assignment; 4],
    shared: &'a Snapshots,
    slot: usize,
    applied: Versions,
}
impl Writer<'_> {
    pub(crate) fn publish(&mut self, controls: &Controls) {
        // SAFETY: only this endpoint owns its slot until the exchange.
        let target = unsafe { &mut *self.shared.slots[self.slot].get() };
        target.settings = controls.settings;
        target.settings.literal_keys = (controls.page == Page::Seq
            && controls.picker.is_none()
            && (controls.patterns.recording || controls.patterns.editing_notes()))
        .then_some(controls.channel);
        target.assignments = controls.patterns.assignments();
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
    pub(crate) fn assignments(&self) -> [Assignment; 4] {
        self.assignments
    }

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
            let next = snapshot.assignments[ch];
            if next != self.assignments[ch] {
                rack.assign(ch, next.instrument, slot);
                if !next.instrument.is_melodic() {
                    apply_kit(rack, ch, &snapshot.settings.kits[ch], None);
                }
                self.assignments[ch] = next;
            } else {
                rack.sequence.select(ch, slot);
            }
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
    active: AtomicU32,
    gates: [AtomicU64; 4],
    assignments: [AtomicU32; 4],
    // Each playhead carries the sounding slot, even before the audio thread
    // has received a newly selected one from the UI.
    steps: [AtomicU64; 4],
}
impl Meters {
    pub(crate) const fn new() -> Self {
        Self {
            peaks: [const { AtomicU32::new(0) }; 4],
            active: AtomicU32::new(0),
            gates: [const { AtomicU64::new(0) }; 4],
            assignments: [const { AtomicU32::new(0) }; 4],
            steps: [const { AtomicU64::new(u64::MAX) }; 4],
        }
    }
    pub(crate) fn publish(
        &self,
        rack: &Rack<impl Port>,
        peaks: [u8; 4],
        assignments: [Assignment; 4],
    ) {
        for (meter, level) in self.peaks.iter().zip(peaks) {
            meter.fetch_max(u32::from(level), Relaxed);
        }
        self.active
            .store(u32::from_le_bytes(rack.active_drums()), Relaxed);
        for (i, meter) in self.steps.iter().enumerate() {
            // Publish root, velocity, and six pitches as one observation.
            // MIDI pitch zero is valid, so use bit seven for each open gate.
            let mut gate = [0; 8];
            if let Some(note) = rack.gate(i) {
                gate[0] = note.number;
                gate[1] = note.velocity;
                if assignments[i].instrument.is_polyphonic() {
                    let pitches = rack.poly_notes(i).map(|n| n.map_or(0, |p| p | 0x80));
                    gate[2..].copy_from_slice(&pitches);
                }
            }
            self.gates[i].store(u64::from_le_bytes(gate), Relaxed);
            let (slot, step) = rack.sequence.position(i).unwrap_or((255, 255));
            let [lo, hi, ..] = rack.sequence.generation().to_le_bytes();
            // Keep the loop visit and the cursor in the same observation.
            // Otherwise two attacks across a wrap can become a single chord.
            let [a, b, c, d] = rack.sequence.sounding_step().to_le_bytes();
            meter.store(
                u64::from_le_bytes([slot, step, lo, hi, a, b, c, d]),
                Relaxed,
            );
            // Publish after the playhead and voice lamps. A fast round
            // trip to the same engine and slot still invalidates both.
            self.assignments[i].store(
                assignments[i].generation,
                core::sync::atomic::Ordering::Release,
            );
        }
    }
    fn current(&self, channel: usize, assignment: Assignment) -> bool {
        self.assignments[channel].load(core::sync::atomic::Ordering::Acquire)
            == assignment.generation
    }
    pub(crate) fn active(&self, channel: usize, assignment: Assignment) -> u8 {
        if self.current(channel, assignment) {
            self.active.load(Relaxed).to_le_bytes()[channel]
        } else {
            0
        }
    }
    pub(crate) fn gate(&self, channel: usize, assignment: Assignment) -> Option<Note> {
        if !self.current(channel, assignment) {
            return None;
        }
        let [number, velocity, ..] = self.gates[channel].load(Relaxed).to_le_bytes();
        (velocity != 0).then_some(Note { number, velocity })
    }
    pub(crate) fn poly_notes(
        &self,
        channel: usize,
        assignment: Assignment,
    ) -> [Option<u8>; VOICES] {
        if !assignment.instrument.is_polyphonic() || !self.current(channel, assignment) {
            return [None; VOICES];
        }
        let bytes = self.gates[channel].load(Relaxed).to_le_bytes();
        core::array::from_fn(|i| {
            let pitch = bytes[i + 2];
            (pitch & 0x80 != 0).then_some(pitch & 0x7f)
        })
    }
    pub(crate) fn clear(&self) {
        self.take_peaks();
        self.active.store(0, Relaxed);
        for gate in &self.gates {
            gate.store(0, Relaxed);
        }
        for generation in &self.assignments {
            generation.store(0, Relaxed);
        }
        for step in &self.steps {
            step.store(u64::MAX, Relaxed);
        }
    }
    /// A stopped/started transport can still have a previous block on
    /// display. Only use playheads from the current run.
    pub(crate) fn position(
        &self,
        channel: usize,
        transport: Transport,
        assignment: Assignment,
    ) -> Option<(u8, u8)> {
        self.playhead(channel, transport, assignment)
            .map(|(slot, step, _)| (slot, step))
    }
    fn playhead(
        &self,
        channel: usize,
        transport: Transport,
        assignment: Assignment,
    ) -> Option<(u8, u8, u32)> {
        if !self.current(channel, assignment) {
            return None;
        }
        let [slot, step, lo, hi, s0, s1, s2, s3] = self.steps[channel].load(Relaxed).to_le_bytes();
        let [a, b, ..] = transport.generation.to_le_bytes();
        (transport.playing() && (lo, hi) == (a, b) && step < 64).then_some((
            slot,
            step,
            u32::from_le_bytes([s0, s1, s2, s3]),
        ))
    }
    pub(crate) fn record_step(
        &self,
        channel: usize,
        transport: Transport,
        wanted: u8,
        assignment: Assignment,
    ) -> Option<(u8, u32)> {
        let (slot, step, elapsed) = self.playhead(channel, transport, assignment)?;
        (slot == wanted).then_some((step, elapsed))
    }
    pub(crate) fn take_peaks(&self) -> [u8; 4] {
        core::array::from_fn(|i| self.peaks[i].swap(0, Relaxed).to_le_bytes()[0])
    }
}

#[cfg(test)]
mod tests;
