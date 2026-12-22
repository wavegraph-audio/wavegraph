//! Held-note ownership across panel keys, MIDI channels and instrument swaps.

use crate::{
    instrument::{Gate, GuitarWheel, Message, Note, Part, RoutedEvents, Track, at},
    panel::{Assignment, CHANNELS, Channel, ChordMemory},
    sequencer::DrumMessage,
};
use fm1::trs_midi::midly::{
    MidiMessage,
    live::{LiveEvent, SystemRealtime},
};
use fm1_controls::PianoKey;
use heapless::Vec;
use wavegraph_909::Voice as Drum;
use wavegraph_arp::Chord;
use wavegraph_dsp::bytecode::Error;
use wavegraph_voices::keyboard::POLYPHONY;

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
/// Only drum STEP uses this delay. Live pads and REC still respond immediately.
#[derive(Clone, Copy, Default)]
pub(super) enum DrumTap {
    #[default]
    Idle,
    Waiting {
        remaining: u8,
        velocity: u8,
        erase: bool,
        turn: Option<i8>,
    },
    Held {
        remove: bool,
    },
}

/// Apply the strike first if a K3 turn coincides with a new hit.
#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct DrumAction {
    pub(super) strike: Option<(u8, bool)>,
    pub(super) delta: i8,
}

impl DrumTap {
    /// A waiting key follows a simultaneous row choice. An established
    /// hold must never delete a hit on a different row at key-up.
    pub(super) fn change_voice(&mut self) {
        if matches!(self, Self::Held { .. }) {
            *self = Self::Idle;
        }
    }

    pub(super) fn scan(
        &mut self,
        pressed: Option<(u8, bool)>,
        down: bool,
        delta: i8,
        lit: impl FnOnce() -> bool,
    ) -> DrumAction {
        let mut action = DrumAction::default();
        if let Some((velocity, erase)) = pressed {
            *self = Self::Waiting {
                remaining: 8,
                velocity,
                erase,
                turn: (delta != 0).then_some(delta),
            };
            return action;
        }
        match self {
            Self::Idle => (),
            Self::Waiting {
                remaining,
                velocity,
                erase,
                turn,
            } => {
                // A return to the starting velocity is still an edit gesture.
                if delta != 0 {
                    *turn = Some(turn.unwrap_or_default().saturating_add(delta));
                }
                *remaining = remaining.saturating_sub(1);
                if *remaining != 0 {
                    return action;
                }
                if *erase {
                    action.strike = Some((*velocity, true));
                    *self = Self::Idle;
                    return action;
                }
                // Write empty steps now for audition. Delay removal of a lit
                // step until release so playback continues under the knob.
                let present = lit();
                let remove = present && turn.is_none();
                if !present || (!down && remove) {
                    action.strike = Some((*velocity, false));
                }
                action.delta = turn.unwrap_or_default();
                *self = if down {
                    Self::Held { remove }
                } else {
                    Self::Idle
                };
            }
            Self::Held { remove } => {
                *remove &= delta == 0;
                action.delta = delta;
                if !down {
                    if *remove && lit() {
                        action.strike = Some((127, false));
                    }
                    *self = Self::Idle;
                }
            }
        }
        action
    }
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
enum Port {
    Usb,
    Trs,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Key {
    // The panel identifies a physical key before octave or pad mapping.
    // Each MIDI port instead owns one key per incoming pitch.
    port: Option<Port>,
    number: u8,
}

impl Key {
    fn panel(number: u8) -> Self {
        Self { port: None, number }
    }

    fn midi(port: Port, number: u8) -> Self {
        Self {
            port: Some(port),
            number,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Held {
    key: Key,
    note: Note,
    strike: u32,
}

// A pitch may be held by the panel, USB, and TRS at once. Keep all strikes
// in order, including notes currently stolen by a newer note.
pub(super) struct Keys<const PANEL: usize> {
    channels: [ChannelKeys<PANEL>; CHANNELS],
    midi_epoch: u32,
    pub(super) memory: ChordMemory,
}

struct ChannelKeys<const PANEL: usize> {
    midi: Vec<Held, { 2 * MIDI_NOTES }>,
    panel: Vec<Held, PANEL>,
    serial: u32,
    phrase: u32,
    chord: Chord,
    latch: bool,
    // The arp keeps one entry per pitch even when several sources hold it.
    // Remember the last owner after release so a reset can remove just its
    // latched pitches. Entries outside the current chord are never read.
    chord_owner: [Option<Port>; MIDI_NOTES],
    // Slide and the guitar wheel are momentary, unlike stored CC edits.
    // A track has only one of these controls at a time.
    gesture_owner: Option<Port>,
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
            chord_owner: [None; MIDI_NOTES],
            gesture_owner: None,
        }
    }

    fn release(&mut self, key: Key) {
        let held = match key.port {
            Some(_) => &mut self.midi[..],
            None => &mut self.panel[..],
        };
        if let Some(index) = held.iter().position(|held| held.key == key) {
            let old = match key.port {
                Some(_) => self.midi.remove(index),
                None => self.panel.remove(index),
            };
            if !self
                .midi
                .iter()
                .chain(&self.panel)
                .any(|held| held.note.number == old.note.number)
            {
                self.chord_owner[usize::from(old.note.number)] = key.port;
                self.chord
                    .input(MidiAction::Off(old.note.number), self.latch);
            }
        }
    }

    fn press(&mut self, key: Key, note: Note) {
        self.release(key);
        if self.midi.is_empty() && self.panel.is_empty() {
            self.phrase = self.phrase.wrapping_add(1);
        }
        self.serial = self.serial.wrapping_add(1);
        self.chord_owner[usize::from(note.number)] = key.port;
        self.chord.input(MidiAction::On(note), self.latch);
        let held = Held {
            key,
            note,
            strike: self.serial,
        };
        match key.port {
            Some(_) => assert!(self.midi.push(held).is_ok(), "128 pitches per MIDI port"),
            None => assert!(self.panel.push(held).is_ok(), "one press per panel key"),
        }
    }

    fn reset_port(&mut self, port: Port, track: &mut Track) {
        self.midi.retain(|held| {
            self.chord_owner[usize::from(held.note.number)] = held.key.port;
            held.key.port != Some(port)
        });
        // A surviving hold takes precedence over the previous owner.
        // Filtering in place preserves arp order and unrelated latches.
        for held in self.midi.iter().chain(&self.panel) {
            self.chord_owner[usize::from(held.note.number)] = held.key.port;
        }
        self.chord
            .retain(|n| self.chord_owner[usize::from(n)] != Some(port));
        if self.gesture_owner == Some(port) {
            track.bass.slide = false;
            track.set_guitar_wheel(GuitarWheel::Mod(0));
            self.gesture_owner = None;
        }
    }

    /// Capture real holds before voice stealing or arpeggiation. In
    /// particular, a latched arp pitch has no finger to learn from.
    fn learn(&self) -> Option<wavegraph_voices::Chord> {
        let held = self.panel.iter().chain(&self.midi);
        wavegraph_voices::Chord::learn(held.map(|held| held.note.number))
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
            memory: ChordMemory::EMPTY,
        }
    }

    pub(super) fn clear(&mut self, channel: Channel) {
        let keys = &mut self.channels[channel.index()];
        keys.midi.clear();
        keys.panel.clear();
        keys.chord.clear();
        keys.latch = false;
        keys.gesture_owner = None;
    }

    fn reset_port(&mut self, port: Port, tracks: &mut [Track; CHANNELS]) {
        for (keys, track) in self.channels.iter_mut().zip(tracks) {
            keys.reset_port(port, track);
        }
    }

    pub(super) fn panel(&mut self, before: &[Press], now: &[Press], tracks: &[Track; CHANNELS]) {
        // A complete snapshot recovers held and released keys after a dropped sweep.
        for old in before.iter().filter(|old| !now.contains(old)) {
            self.channels[old.channel.index()].release(Key::panel(old.key));
        }
        for new in now.iter().filter(|new| !before.contains(new)) {
            let track = &tracks[new.channel.index()];
            if new.generation != track.assignment.generation {
                continue;
            }
            self.channels[new.channel.index()].press(Key::panel(new.key), new.note);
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
                self.reset_port(Port::Usb, tracks);
                self.midi_epoch = epoch;
            }
            // A disconnect can leave held notes without queuing another packet.
            let Some(event) = event else { break };
            let track = &mut tracks[event.channel.index()];
            if event.epoch == epoch && event.generation == track.assignment.generation {
                self.input(Port::Usb, event.channel, event.action, track);
            }
        }
    }

    pub(super) fn reset_trs(&mut self, tracks: &mut [Track; CHANNELS]) {
        self.reset_port(Port::Trs, tracks);
    }

    pub(super) fn trs(&mut self, tracks: &mut [Track; CHANNELS], event: LiveEvent<'_>) {
        let (channel, message) = match event {
            LiveEvent::Midi { channel, message } => (channel, message),
            LiveEvent::Realtime(SystemRealtime::Reset) => return self.reset_trs(tracks),
            _ => return,
        };
        let Some(&channel) = Channel::ALL.get(usize::from(channel.as_int())) else {
            return;
        };
        let track = &mut tracks[channel.index()];
        let action = match message {
            MidiMessage::NoteOn { key, vel } if vel.as_int() != 0 => MidiAction::On(Note {
                number: key.as_int(),
                velocity: vel.as_int(),
            })
            .into(),
            MidiMessage::NoteOn { key, .. } | MidiMessage::NoteOff { key, .. } => {
                MidiAction::Off(key.as_int()).into()
            }
            MidiMessage::Controller { controller, value } => {
                MidiAction::Control(controller.as_int(), value.as_int()).into()
            }
            MidiMessage::PitchBend { bend } if track.assignment.part == Part::Guitar => {
                InputAction::PitchBend(bend.as_int())
            }
            _ => return,
        };
        self.input(Port::Trs, channel, action, track);
    }

    #[cfg(test)]
    pub(super) fn midi(&mut self, channel: Channel, action: MidiAction, track: &mut Track) {
        self.input(Port::Usb, channel, action.into(), track);
    }

    fn input(&mut self, port: Port, channel: Channel, action: InputAction, track: &mut Track) {
        let keys = &mut self.channels[channel.index()];
        let action = match action {
            InputAction::Midi(action) => action,
            InputAction::PitchBend(value) => {
                keys.gesture_owner = Some(port);
                return track.set_guitar_wheel(GuitarWheel::Pitch(value));
            }
            InputAction::Native(id, value) => return track.set_native(id, value),
        };
        match action {
            MidiAction::On(note) => {
                keys.press(Key::midi(port, note.number), note);
                if let Some(voice) = track.assignment.part.drum(note.number)
                    && let Some(hits) = track.drum_hits_mut()
                {
                    hits.midi.push(voice, note.velocity);
                }
            }
            MidiAction::Off(note) => keys.release(Key::midi(port, note)),
            MidiAction::Control(120 | 123, _) => keys.reset_port(port, track),
            MidiAction::Control(1, value) if track.assignment.part == Part::Guitar => {
                keys.gesture_owner = Some(port);
                track.set_guitar_wheel(GuitarWheel::Mod(value));
            }
            MidiAction::Control(1, value) => {
                track.lfo.depth = value;
            }
            MidiAction::Control(cc, value) if track.assignment.part == Part::Bass => {
                if cc == crate::bass::CC_SLIDE {
                    keys.gesture_owner = Some(port);
                }
                track.bass.set_midi(cc, value, &mut track.voice);
            }
            MidiAction::Control(cc, value) => track.map_control(cc, value),
        }
    }

    pub(super) fn chord(&self, channel: Channel) -> &Chord {
        &self.channels[channel.index()].chord
    }

    /// Route a VOICE MODE sweep after updating all three live inputs.
    pub(super) fn edit_voices(
        &mut self,
        channel: Channel,
        track: &mut Track,
        select: i8,
        algorithm: i8,
        sel: bool,
        knobs: [i8; 4],
    ) {
        if select == 0 && algorithm == 0 && !sel && knobs == [0; 4] {
            return;
        }
        self.memory.dismiss();
        track.edit_voice_mode(select, algorithm, sel, knobs[0]);
        if track.assignment.part != Part::Guitar {
            let keys = &self.channels[channel.index()];
            self.memory
                .edit(&mut track.polyphony, knobs, || keys.learn());
        }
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

#[cfg(test)]
mod drum_taps {
    use super::{DrumAction, DrumTap};

    fn press(erase: bool) -> DrumTap {
        let mut tap = DrumTap::default();
        assert_eq!(
            tap.scan(Some((78, erase)), true, 0, || false),
            DrumAction::default()
        );
        tap
    }

    fn settle(tap: &mut DrumTap, down: bool, lit: bool) -> DrumAction {
        for _ in 0..7 {
            assert_eq!(tap.scan(None, down, 0, || lit), DrumAction::default());
        }
        tap.scan(None, down, 0, || lit)
    }

    #[test]
    fn short_taps_keep_the_strike_and_modifier_across_row_selection() {
        for erase in [true, false] {
            let mut tap = press(erase);
            tap.change_voice();
            assert_eq!(settle(&mut tap, false, true).strike, Some((78, erase)));
            assert_eq!(tap.scan(None, false, 0, || true), DrumAction::default());
        }
    }

    #[test]
    fn empty_steps_sound_on_press_and_lit_steps_toggle_on_release() {
        for lit in [false, true] {
            let mut tap = press(false);
            assert_eq!(settle(&mut tap, true, lit).strike.is_some(), !lit);
            assert_eq!(tap.scan(None, false, 0, || true).strike.is_some(), lit);
        }
    }

    #[test]
    fn turns_include_the_last_sweep_and_cancel_deletion() {
        for lit in [false, true] {
            let mut tap = press(false);
            settle(&mut tap, true, lit);
            assert_eq!(tap.scan(None, true, -3, || true).delta, -3);
            assert_eq!(
                tap.scan(None, false, 1, || true),
                DrumAction {
                    strike: None,
                    delta: 1
                }
            );
        }
        let mut tap = press(false);
        settle(&mut tap, true, true);
        tap.change_voice();
        assert_eq!(tap.scan(None, false, 0, || true), DrumAction::default());
    }

    #[test]
    fn turns_during_settling_neither_delete_a_hit_nor_override_sel() {
        for erase in [false, true] {
            let mut tap = press(erase);
            for delta in [2, -2, 0, 0, 0, 0, 0] {
                assert_eq!(tap.scan(None, true, delta, || true), DrumAction::default());
            }
            let action = tap.scan(None, true, 0, || true);
            assert_eq!(action.strike, erase.then_some((78, true)));
            assert_eq!(tap.scan(None, false, 0, || true), DrumAction::default());
        }
    }
}
