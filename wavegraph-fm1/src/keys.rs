//! Held-note ownership across panel keys, MIDI channels and instrument swaps.

use crate::{
    instrument::{Gate, GuitarWheel, Message, Note, Part, RoutedEvents, Track, at},
    panel::{Assignment, CHANNELS, Channel},
    sequencer::DrumMessage,
};
use fm1_controls::PianoKey;
use heapless::Vec;
use wavegraph_909::Voice as Drum;
use wavegraph_arp::Chord;
use wavegraph_dsp::bytecode::Error;
use wavegraph_wavetable::POLYPHONY;

/// Keep the strike velocity when a transposition lands outside the MIDI range.
pub(super) fn transpose(note: Note, semitones: i8) -> Note {
    Note {
        number: note.number.saturating_add_signed(semitones).min(127),
        ..note
    }
}

/// Raw indices for the sequencer, mixer and beat FX key maps.
const fn indices<const N: usize>(keys: [PianoKey; N]) -> [u8; N] {
    let mut out = [0; N];
    let mut i = 0;
    while i < N {
        out[i] = keys[i].index();
        i = i.saturating_add(1);
    }
    out
}

pub(super) const STEP_KEYS: [u8; 16] = indices(PianoKey::WHITE);
pub(super) const BLACK_KEYS: [u8; 11] = indices(PianoKey::BLACK);

/// The upper probe keys can report a strike before the lower pressure keys.
/// Allow two four-sweep touch cycles (8.8 ms) for a simultaneous row choice.
/// Only ROWS uses this delay. Live pads and REC still respond immediately.
#[derive(Clone, Copy, Default)]
pub(super) struct DrumTap {
    remaining: u8,
    velocity: u8,
    erase: bool,
}

impl DrumTap {
    pub(super) fn scan(&mut self, pressed: Option<(u8, bool)>) -> Option<(u8, bool)> {
        if let Some((velocity, erase)) = pressed {
            self.remaining = 8;
            self.velocity = velocity;
            self.erase = erase;
            return None;
        }
        self.remaining = self.remaining.checked_sub(1)?;
        (self.remaining == 0).then_some((self.velocity, self.erase))
    }
}

#[test]
fn drum_tap_retains_the_original_strike_until_the_voice_keys_settle() {
    let mut tap = DrumTap::default();
    assert_eq!(tap.scan(None), None);
    assert_eq!(tap.scan(Some((78, true))), None);
    for _ in 0..7 {
        assert_eq!(tap.scan(None), None);
    }
    assert_eq!(tap.scan(None), Some((78, true)));
    assert_eq!(tap.scan(None), None);
}

/// A polyphonic key and its strike generation, retained across dropped scans.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct PolyKey {
    pub(super) note: Option<Note>,
    pub(super) strike: u32,
}

impl PolyKey {
    pub(super) const EMPTY: Self = Self {
        note: None,
        strike: 0,
    };
}

const MIDI_NOTES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Press {
    key: u8,
    channel: Channel,
    generation: u32,
    note: Note,
    strike: u32,
}

/// Ordered strikes between audio snapshots. A generation change starts a fresh log.
/// Capacity covers one full producer queue. If the consumer misses more than
/// a whole history, it resumes with the newest N strikes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct HitLog<const N: usize> {
    total: u32,
    hits: [(Drum, u8); N],
}

impl<const N: usize> HitLog<N> {
    const MASK: usize = {
        assert!(N.is_power_of_two());
        N - 1
    };

    pub(super) const EMPTY: Self = Self {
        total: 0,
        hits: [(Drum::Kick, 0); N],
    };

    pub(super) fn total(&self) -> u32 {
        self.total
    }

    pub(super) fn push(&mut self, drum: Drum, velocity: u8) {
        self.hits[(self.total as usize) & Self::MASK] = (drum, velocity);
        self.total = self.total.wrapping_add(1);
    }

    pub(super) fn append_since(
        &self,
        previous: u32,
        events: &mut RoutedEvents,
    ) -> Result<(), Error> {
        let count = (self.total.wrapping_sub(previous) as usize).min(N);
        let start = (self.total as usize).wrapping_sub(count);
        for offset in 0..count {
            let (voice, velocity) = self.hits[start.wrapping_add(offset) & Self::MASK];
            events
                .push(at(Message::Drum(DrumMessage::Trigger(voice, velocity))))
                .map_err(|_| Error::Capacity)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) struct PanelPads {
    generation: u32,
    strikes: HitLog<8>,
}

impl PanelPads {
    pub(super) fn apply(self, track: &mut Track) {
        if self.generation == track.assignment.generation
            && let Some(hits) = track.drum_hits_mut()
        {
            hits.panel = self.strikes;
        }
    }
}

/// Overrides to each instrument's starting key map, published to the scanner.
/// A key can arrive in the same scan as an instrument swap, before the
/// new track has published its settings. Only apply a matching override.
#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub enum KeyMap {
    #[default]
    Default,
    Slices,
    FmUnshifted,
    BassGuitar,
}

impl KeyMap {
    pub(super) fn for_track(track: &Track) -> Self {
        if track.amen_slices() {
            Self::Slices
        } else if track.assignment.part == Part::Fm && !track.fm.is_marimba() {
            Self::FmUnshifted
        } else if track.guitar().0.tone == wavegraph_guitar::Tone::Bass {
            Self::BassGuitar
        } else {
            Self::Default
        }
    }
}

pub(super) struct Piano<const KEYS: usize> {
    pub(super) octave: i8,
    pub(super) held: Vec<Press, KEYS>,
    pub(super) pads: [PanelPads; CHANNELS],
    serial: u32,
}

impl<const KEYS: usize> Piano<KEYS> {
    pub(super) const fn new() -> Self {
        Self {
            octave: 0,
            pads: [PanelPads {
                generation: 0,
                strikes: HitLog::EMPTY,
            }; CHANNELS],
            held: Vec::new(),
            serial: 0,
        }
    }

    pub(super) fn shift_octave(&mut self, delta: i8) {
        self.octave = self.octave.saturating_add(delta).clamp(-3, 3);
    }

    pub(super) fn event(&mut self, channel: Channel, assignment: Assignment, event: MidiAction) {
        match event {
            MidiAction::On(note) => {
                self.press(channel, assignment, note);
            }
            MidiAction::Off(key) => self.release(key),
            MidiAction::Control(..) => (),
        }
    }

    fn mapped_note(&self, part: Part, key: Note, map: KeyMap) -> Option<Note> {
        if part.is_kit() {
            let pad = PianoKey::WHITE[..6]
                .iter()
                .position(|p| p.midi_note() == key.number)?;
            let drum = part.pads().get(pad)?;
            Some(Note {
                number: part.pad_note(*drum),
                ..key
            })
        } else {
            // Place Marimba and fretless bass in their playing registers
            // at the key edge. REC captures the sounding note, so playback
            // and incoming MIDI need no extra octave shift.
            let octave = match part {
                Part::Bass => self.octave.saturating_sub(1),
                Part::Fm if map != KeyMap::FmUnshifted => self.octave.saturating_add(2),
                Part::Guitar if map == KeyMap::BassGuitar => self.octave.saturating_sub(2),
                _ => self.octave,
            };
            Some(transpose(key, octave.saturating_mul(12)))
        }
    }

    pub(super) fn press(
        &mut self,
        channel: Channel,
        assignment: Assignment,
        key: Note,
    ) -> Option<Note> {
        self.keyboard_note(channel, assignment, key, KeyMap::Default, false)
    }

    pub(super) fn keyboard_note(
        &mut self,
        channel: Channel,
        assignment: Assignment,
        key: Note,
        map: KeyMap,
        erase: bool,
    ) -> Option<Note> {
        let note = if assignment.part == Part::Sampler && map == KeyMap::Slices {
            if key.number != 60 && !crate::assets::PAD_NOTES.contains(&key.number) {
                return None;
            }
            key
        } else {
            self.mapped_note(assignment.part, key, map)?
        };
        if !erase {
            self.press_mapped(channel, assignment, key.number, note);
        }
        Some(note)
    }

    pub(super) fn press_mapped(
        &mut self,
        channel: Channel,
        assignment: Assignment,
        key: u8,
        note: Note,
    ) {
        self.release(key);
        if let Some(drum) = assignment.part.drum(note.number) {
            let pads = &mut self.pads[channel.index()];
            if pads.generation != assignment.generation {
                *pads = PanelPads {
                    generation: assignment.generation,
                    strikes: HitLog::EMPTY,
                };
            }
            pads.strikes.push(drum, note.velocity);
        }
        self.serial = self.serial.wrapping_add(1);
        let press = Press {
            key,
            channel,
            generation: assignment.generation,
            note,
            strike: self.serial,
        };
        assert!(self.held.push(press).is_ok(), "one press per physical key");
    }

    pub(super) fn release(&mut self, key: u8) {
        if let Some(index) = self.held.iter().position(|press| press.key == key) {
            self.held.remove(index);
        }
    }
}

pub(super) use wavegraph_dsp::midi::MidiMessage as MidiAction;

/// A queued USB MIDI message tagged with its session and track assignment.
pub(super) struct MidiEvent {
    pub(super) epoch: u32,
    pub(super) generation: u32,
    pub(super) channel: Channel,
    pub(super) action: InputAction,
}

pub(super) enum InputAction {
    Midi(MidiAction),
    PitchBend(i16),
    Native(u16, f32),
}

impl From<MidiAction> for InputAction {
    fn from(action: MidiAction) -> Self {
        Self::Midi(action)
    }
}

/// Keep live pitch bend out of the shared note/CC clip format. Ignore it
/// before queuing on strips without a pitch wheel, even during a sweep.
pub(super) fn decode_input(
    packet: [u8; 4],
    assignments: &[Assignment; CHANNELS],
) -> Option<(Channel, InputAction)> {
    if let [0x0e, status @ 0xe0..=0xef, lo @ 0..=127, hi @ 0..=127] = packet {
        let channel = *Channel::ALL.get(usize::from(status & 15))?;
        if assignments[channel.index()].part != Part::Guitar {
            return None;
        }
        // MIDI sends the low seven bits first. Subtract the center
        // (0x2000) from the 14-bit value to get -8192 through +8191.
        let raw = (i16::from(hi) << 7) | i16::from(lo);
        return Some((channel, InputAction::PitchBend(raw.saturating_sub(8192))));
    }
    decode_midi(packet).map(|(channel, action)| (channel, action.into()))
}

pub(super) fn decode_midi([header, status, key, value]: [u8; 4]) -> Option<(Channel, MidiAction)> {
    if header != status >> 4 {
        return None;
    }
    let channel = *Channel::ALL.get(usize::from(status & 0x0f))?;
    Some((channel, MidiAction::decode([status, key, value])?))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Key {
    Panel(u8),
    Midi(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Held {
    key: Key,
    note: Note,
    strike: u32,
}

// A pitch may be held by both a physical key and a MIDI key on the same channel.
// Keep both in strike order, including notes currently stolen by a newer note.
pub(super) struct Keys<const PANEL: usize> {
    channels: [ChannelKeys<PANEL>; CHANNELS],
    midi_epoch: u32,
}

struct ChannelKeys<const PANEL: usize> {
    midi: Vec<Held, MIDI_NOTES>,
    panel: Vec<Held, PANEL>,
    serial: u32,
    phrase: u32,
    chord: Chord,
    latch: bool,
    chord_has_midi: bool,
}

impl<const PANEL: usize> ChannelKeys<PANEL> {
    const fn new() -> Self {
        Self {
            midi: Vec::new(),
            panel: Vec::new(),
            serial: 0,
            phrase: 0,
            chord: Chord::new(),
            latch: false,
            chord_has_midi: false,
        }
    }

    fn release(&mut self, key: Key) {
        let held = match key {
            Key::Midi(_) => &mut self.midi[..],
            Key::Panel(_) => &mut self.panel[..],
        };
        if let Some(index) = held.iter().position(|held| held.key == key) {
            let old = match key {
                Key::Midi(_) => self.midi.remove(index),
                Key::Panel(_) => self.panel.remove(index),
            };
            if !self
                .midi
                .iter()
                .chain(&self.panel)
                .any(|held| held.note.number == old.note.number)
            {
                self.chord
                    .input(MidiAction::Off(old.note.number), self.latch);
            }
        }
    }

    fn press(&mut self, key: Key, note: Note) {
        self.release(key);
        if self.midi.is_empty() && self.panel.is_empty() {
            self.phrase = self.phrase.wrapping_add(1);
            self.chord_has_midi = false;
        }
        self.serial = self.serial.wrapping_add(1);
        self.chord_has_midi |= matches!(key, Key::Midi(_));
        self.chord.input(MidiAction::On(note), self.latch);
        let held = Held {
            key,
            note,
            strike: self.serial,
        };
        match key {
            Key::Midi(_) => assert!(self.midi.push(held).is_ok(), "128 MIDI pitches"),
            Key::Panel(_) => assert!(self.panel.push(held).is_ok(), "one press per panel key"),
        }
    }

    fn event(&mut self, source: Key, event: MidiAction) {
        match event {
            MidiAction::On(note) => self.press(source, note),
            MidiAction::Off(_) => self.release(source),
            MidiAction::Control(..) => (),
        }
    }

    fn clear_midi(&mut self) {
        self.midi.clear();
        self.chord_has_midi = false;
        self.chord.clear();
        for held in &self.panel {
            self.chord.input(MidiAction::On(held.note), false);
        }
    }

    fn latest(&self) -> [PolyKey; POLYPHONY] {
        let mut midi = self.midi.iter().rev().peekable();
        let mut panel = self.panel.iter().rev().peekable();
        core::array::from_fn(|_| {
            let next = match (midi.peek(), panel.peek()) {
                (Some(m), Some(p)) if p.strike.wrapping_sub(m.strike) < (1 << 31) => panel.next(),
                (Some(_), _) => midi.next(),
                (None, _) => panel.next(),
            };
            next.map_or(PolyKey::EMPTY, |held| PolyKey {
                note: Some(held.note),
                strike: held.strike,
            })
        })
    }
}

impl<const PANEL: usize> Keys<PANEL> {
    pub(super) const fn new() -> Self {
        Self {
            channels: [const { ChannelKeys::new() }; CHANNELS],
            midi_epoch: 0,
        }
    }

    pub(super) fn clear(&mut self, channel: Channel) {
        let keys = &mut self.channels[channel.index()];
        keys.midi.clear();
        keys.panel.clear();
        keys.chord.clear();
        keys.latch = false;
        keys.chord_has_midi = false;
    }

    pub(super) fn clear_midi(&mut self) {
        for keys in &mut self.channels {
            // A cable or session change must not interrupt a panel-only latch.
            if keys.chord_has_midi {
                keys.clear_midi();
            }
        }
    }

    pub(super) fn panel(&mut self, before: &[Press], now: &[Press], tracks: &[Track; CHANNELS]) {
        // A complete snapshot recovers held and released keys after a dropped sweep.
        for old in before.iter().filter(|old| !now.contains(old)) {
            self.channels[old.channel.index()]
                .event(Key::Panel(old.key), MidiAction::Off(old.note.number));
        }
        for new in now.iter().filter(|new| !before.contains(new)) {
            let track = &tracks[new.channel.index()];
            if new.generation != track.assignment.generation {
                continue;
            }
            self.channels[new.channel.index()].event(Key::Panel(new.key), MidiAction::On(new.note));
        }
    }

    pub(super) fn drain_midi(
        &mut self,
        tracks: &mut [Track; CHANNELS],
        mut events: impl Iterator<Item = MidiEvent>,
        mut read_epoch: impl FnMut() -> u32,
    ) {
        loop {
            // USB can start a new session and enqueue its first note between dequeues.
            let event = events.next();
            let epoch = read_epoch();
            if epoch != self.midi_epoch {
                self.clear_midi();
                for track in tracks.iter_mut() {
                    track.bass.slide = false;
                    track.set_guitar_wheel(GuitarWheel::Mod(0));
                }
                self.midi_epoch = epoch;
            }
            // A disconnect can leave held notes without queuing another packet.
            let Some(event) = event else { break };
            let track = &mut tracks[event.channel.index()];
            if event.epoch == epoch && event.generation == track.assignment.generation {
                match event.action {
                    InputAction::Midi(action) => self.midi(event.channel, action, track),
                    InputAction::PitchBend(value) => {
                        track.set_guitar_wheel(GuitarWheel::Pitch(value))
                    }
                    InputAction::Native(id, value) => track.set_native(id, value),
                }
            }
        }
    }

    pub(super) fn midi(&mut self, channel: Channel, action: MidiAction, track: &mut Track) {
        let keys = &mut self.channels[channel.index()];
        match action {
            MidiAction::On(note) if track.assignment.part.is_kit() => {
                keys.event(Key::Midi(note.number), action);
                if let Some(voice) = track.assignment.part.drum(note.number)
                    && let Some(hits) = track.drum_hits_mut()
                {
                    hits.midi.push(voice, note.velocity);
                }
            }
            MidiAction::On(note) => keys.event(Key::Midi(note.number), action),
            MidiAction::Off(note) => keys.event(Key::Midi(note), action),
            MidiAction::Control(120 | 123, _) => {
                keys.clear_midi();
                track.bass.slide = false;
                track.set_guitar_wheel(GuitarWheel::Mod(0));
            }
            MidiAction::Control(1, value) if track.assignment.part == Part::Guitar => {
                track.set_guitar_wheel(GuitarWheel::Mod(value));
            }
            MidiAction::Control(1, value) => {
                track.lfo.depth = value;
            }
            MidiAction::Control(cc, value) if track.assignment.part == Part::Bass => {
                track.bass.set_midi(cc, value, &mut track.voice);
            }
            MidiAction::Control(cc, value) => track.map_control(cc, value),
        }
    }

    pub(super) fn chord(&self, channel: Channel) -> &Chord {
        &self.channels[channel.index()].chord
    }

    pub(super) fn set_latch(&mut self, channel: Channel, latch: bool) {
        let keys = &mut self.channels[channel.index()];
        if keys.latch && !latch {
            keys.chord.release_latch();
        }
        keys.latch = latch;
    }

    pub(super) fn snapshot(&self, channel: Channel, track: &mut Track) {
        let keys = &self.channels[channel.index()];
        if track.arp.enabled {
            track.arp_revision = keys.chord.revision();
        }
        if track.assignment.part.is_kit() {
            return;
        }
        let notes = keys.latest();
        if let Some(note) = notes[0].note
            && notes[0].strike != track.voice.gate.phrase
            && notes[0].strike == keys.serial
        {
            track.select_slice(note.number);
        }
        track.voice.gate = Gate {
            note: notes[0].note,
            // Keep the last sampler strike so an uncovered one-shot is not launched twice.
            phrase: if track.assignment.part == Part::Sampler {
                keys.serial
            } else {
                keys.phrase
            },
        };
        if track.assignment.part.is_polyphonic() {
            track.poly_keys = notes;
        }
    }
}
