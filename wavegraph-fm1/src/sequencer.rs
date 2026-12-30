//! FM-1 master transport and one audio-clocked player for all factory patterns.

use crate::bass::{self, CC_SLIDE};
use crate::{
    instrument::{GuitarMode, Message, Note, Part, Track},
    panel::{Assignment, CHANNELS, Channel, Navigation, turn_index},
};
use pattern::{Automation, BAR, ChannelSlots, Clip, KnobHolds, Slot};
use wavegraph_909::{Tr909, Voice};
use wavegraph_core::sample::I24;
use wavegraph_dsp::{Event, Port, Process, ProcessContext, bytecode::Error, midi::MidiMessage};
use wavegraph_sequencer::clip::{self, Cursor, HeldNote, Notes, Playback, Source};

pub(super) mod bank;
pub(super) mod edit;
pub(super) mod generate;
pub(super) mod pattern;
pub(super) mod save;
pub(crate) mod song;
mod take_edit;
use edit::{Address, EDITS, Edits, PadAction, Step, Suppressed};

const SUBSTEPS: usize = pattern::STEPS * 8;
// Local clip modulation of the first channel insert's Saturator Shape.
const CC_SATURATOR_SHAPE: u8 = 20;

pub(super) use wavegraph_sequencer::Transport;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SeqPage {
    Pattern,
    Generate,
    Tempo,
    Jam,
    Take,
    Record,
    Step,
}

/// The stock sequencer puts tempo on page two, knob three.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Sequencer {
    pub(super) page: Option<SeqPage>,
    jam_from_home: bool,
    pub(super) transport: Transport,
    pub(super) channel: Channel,
    pub(super) bar: u8,
    pub(super) cursor: u8,
    pub(super) entry: edit::Entry,
    pub(super) drum_voice: Voice,
    pub(super) drum_pads: bool,
    drum_gesture: bool,
    pub(super) variation: Option<(Address, Slot)>,
    pub(super) take_bar: u8,
    pub(super) edit_revision: u32,
    pub(super) full: bool,
    pub(super) save: save::SaveStatus,
    pub(super) generator: generate::Options,
    pub(super) preview_bars: u8,
    pub(super) preview_dirty: bool,
    pub(crate) jam: song::Jam,
    pub(super) enabled: [bool; CHANNELS],
    /// The pressed bank key is in the dark half of its blink.
    pub(super) pressed_key_dark: bool,
    selected: [ChannelSlots; Part::ALL.len()],
}

impl Sequencer {
    pub(super) const INITIAL: Self = Self {
        page: None,
        jam_from_home: false,
        transport: Transport::INITIAL,
        channel: Channel::One,
        bar: 0,
        cursor: 0,
        entry: edit::Entry::INITIAL,
        drum_voice: Voice::Kick,
        drum_pads: false,
        drum_gesture: false,
        variation: None,
        take_bar: 0,
        edit_revision: 0,
        full: false,
        save: save::SaveStatus::Clean,
        generator: generate::Options::INITIAL,
        preview_bars: 0,
        preview_dirty: false,
        jam: song::Jam::INITIAL,
        enabled: [true; CHANNELS],
        pressed_key_dark: false,
        selected: [ChannelSlots::FIRST; Part::ALL.len()],
    };

    pub(super) fn slot(&self, channel: Channel, part: Part) -> Slot {
        self.selected[part as usize].get(channel)
    }

    pub(super) fn choose(&mut self, part: Part, slot: Slot) {
        self.entry = edit::Entry::INITIAL;
        self.full = false;
        self.selected[part as usize].set(self.channel, slot);
        self.bar = 0;
    }

    pub(super) fn toggle_page(&mut self) {
        self.entry = edit::Entry::INITIAL;
        self.jam_from_home = false;
        self.page = if self.page.is_none() {
            Some(SeqPage::Pattern)
        } else {
            None
        };
    }

    pub(super) fn open_jam_from_home(&mut self) {
        self.page = Some(SeqPage::Jam);
        self.jam_from_home = true;
    }

    pub(super) fn back(&mut self) -> bool {
        self.entry = edit::Entry::INITIAL;
        if self.page == Some(SeqPage::Take) {
            self.page = Some(SeqPage::Jam);
            return true;
        }
        if self.page == Some(SeqPage::Jam) && self.jam_from_home {
            self.jam_from_home = false;
            self.page = None;
            // Let normal HOME navigation restore the instrument view.
            return false;
        }
        if matches!(
            self.page,
            Some(
                SeqPage::Generate | SeqPage::Tempo | SeqPage::Jam | SeqPage::Record | SeqPage::Step
            )
        ) {
            self.page = Some(SeqPage::Pattern);
            true
        } else {
            false
        }
    }

    pub(super) fn turn_bar(&mut self, part: Part, house_m7: bool, detents: i8) {
        if !self.transport.playing() || self.page == Some(SeqPage::Step) {
            let bars = self
                .slot(self.channel, part)
                .factory_clip(part, self.channel, house_m7)
                .bars;
            let bar = turn_index(self.bar, detents, usize::from(bars));
            if self.bar != bar {
                self.entry.leave_bar();
                self.bar = bar;
            }
        }
    }

    pub(crate) fn turn_length(&mut self, edits: &Edits, part: Part, house_m7: bool, delta: i8) {
        if delta != 0
            && self.page == Some(SeqPage::Pattern)
            && edits.adjust_loop(
                part,
                self.channel,
                self.slot(self.channel, part),
                house_m7,
                delta,
            )
        {
            self.edit_revision = self.edit_revision.wrapping_add(1);
        }
    }

    pub(super) fn record(&mut self) {
        self.entry = edit::Entry::INITIAL;
        if self.page == Some(SeqPage::Record) {
            self.page = Some(SeqPage::Pattern);
        } else {
            if !self.transport.playing() {
                self.transport.toggle();
            }
            self.page = Some(SeqPage::Record);
        }
        self.full = false;
    }

    pub(super) fn open_generator(&mut self) {
        self.page = Some(SeqPage::Generate);
        self.full = false;
        self.preview_dirty = false;
    }

    pub(super) fn step_edit(&mut self) {
        self.entry = edit::Entry::INITIAL;
        self.page = if self.page == Some(SeqPage::Step) {
            Some(SeqPage::Pattern)
        } else {
            self.drum_pads = false;
            Some(SeqPage::Step)
        };
        self.full = false;
    }

    pub(super) fn turn_cursor(&mut self, delta: i8) {
        if delta != 0 {
            self.entry.clear_message();
        }
        self.cursor = self.cursor.wrapping_add_signed(delta) & 15;
    }

    /// SELECT follows the same kit-specific order as the labels and black keys.
    /// K4 changes the keyboard layout without losing the selected drum.
    pub(super) fn turn_drum_editor(&mut self, part: Part, select: i8, knob4: i8) {
        if knob4 != 0 {
            self.drum_pads = knob4 > 0;
        }
        if select == 0 || self.drum_pads {
            return;
        }
        let pads = part.pads();
        if let Some((index, _)) = (0u8..)
            .zip(pads)
            .find(|(_, voice)| **voice == self.drum_voice)
        {
            self.drum_voice = pads[usize::from(turn_index(index, select, pads.len()))];
        }
    }

    /// The keyboard addresses sixteenths only in the kit's step editor.
    pub(super) fn drum_row(&self, part: Part) -> Option<Voice> {
        (self.page == Some(SeqPage::Step) && part.is_kit() && !self.drum_pads)
            .then_some(self.drum_voice)
    }

    /// Return a newly written strike for stopped-transport audition.
    pub(super) fn toggle_drum_step(
        &mut self,
        edits: &Edits,
        part: Part,
        step: u8,
        velocity: u8,
        sel_held: bool,
        saved_song: &song::Song,
    ) -> Option<Note> {
        let voice = self.drum_row(part)?;
        if self.save == save::SaveStatus::Saving {
            return None;
        }
        self.cursor = step;
        let at = self.edit_address(part, false, None)?;
        let action = if sel_held {
            PadAction::Erase
        } else {
            PadAction::Toggle(velocity)
        };
        self.begin_drum_edit(edits, at, true);
        let edit = edits.write_pad(at, voice, action);
        self.finish_edit(edits, saved_song, edit.is_some());
        edit?.hit().filter(|_| !self.transport.playing())
    }

    pub(super) fn write_note(
        &mut self,
        edits: &Edits,
        at: Address,
        note: Note,
        erase: bool,
        guitar_mode: GuitarMode,
        saved_song: &song::Song,
    ) {
        if self.save == save::SaveStatus::Saving {
            return;
        }
        self.entry.clear_message();
        if self.entry.active() && !erase {
            self.write_phrase(edits, at, note.number, saved_song);
            return;
        }
        let written = edits.write_in_mode(at, note, erase, guitar_mode);
        self.finish_edit(edits, saved_song, written);
        if written && !erase && !at.part.is_kit() && self.page == Some(SeqPage::Step) {
            self.cursor = self.cursor.wrapping_add(self.entry.stride) & 15;
        }
    }

    pub(super) fn finish_edit(&mut self, edits: &Edits, saved_song: &song::Song, written: bool) {
        self.full = !written;
        if !self.full {
            self.update_edit_status(edits, saved_song);
        }
        self.edit_revision = self.edit_revision.wrapping_add(1);
    }

    pub(super) fn update_edit_status(&mut self, edits: &Edits, saved_song: &song::Song) {
        if self.save != save::SaveStatus::Unavailable {
            self.save = if edits.has_changes() || self.jam.song != *saved_song {
                save::SaveStatus::Changed
            } else {
                save::SaveStatus::Clean
            };
        }
    }

    pub(super) fn edit_address(
        &self,
        part: Part,
        house_m7: bool,
        playing: Option<(Position, BankPosition)>,
    ) -> Option<Address> {
        let selected = self.slot(self.channel, part);
        let (slot, bar, step, house_m7) = match self.page? {
            SeqPage::Record => playing.map_or((selected, 0, 0, house_m7), |(_, bank)| {
                (bank.slot, bank.bar, bank.step, bank.house_m7)
            }),
            SeqPage::Step => (
                selected,
                self.bar
                    .checked_rem(selected.factory_clip(part, self.channel, house_m7).bars)?,
                self.cursor,
                house_m7,
            ),
            _ => return None,
        };
        Some(Address {
            house_m7,
            channel: self.channel,
            part,
            slot,
            bar,
            step,
        })
    }

    /// The scope can focus another channel while the pattern editor is closed.
    pub(super) fn toggle_track(&mut self, channel: Channel) {
        let enabled = &mut self.enabled[channel.index()];
        *enabled = !*enabled;
    }

    pub(super) fn turn(&mut self, select: i8, knob3: i8) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        let index: u8 = match *page {
            SeqPage::Pattern => 0,
            SeqPage::Tempo => 1,
            SeqPage::Jam => 2,
            SeqPage::Take => 3,
            SeqPage::Record | SeqPage::Generate | SeqPage::Step => return,
        };
        let pages = [
            SeqPage::Pattern,
            SeqPage::Tempo,
            SeqPage::Jam,
            SeqPage::Take,
        ];
        *page = pages[usize::from(index.saturating_add_signed(select).min(3))];
        if !matches!(*page, SeqPage::Jam | SeqPage::Take) {
            self.jam_from_home = false;
        }
        if *page == SeqPage::Tempo {
            self.transport.bpm = self
                .transport
                .bpm
                .saturating_add_signed(i16::from(knob3))
                .clamp(30, 300);
        }
    }
}

/// Last rendered sample's position in the shared four-bar loop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Position {
    pub(super) step: u8,
    pub(super) beat_phase: u8,
}

// The shared clock owns exact sample time. The FM-1 retains its display and
// three-beat-effect cycle; clip and arrangement cursors have their own lengths.
#[derive(Clone, Copy)]
struct StepClock {
    clock: wavegraph_sequencer::Clock,
    next: usize,
}

impl StepClock {
    fn new(numerator: u32, denominator: u32) -> Self {
        Self {
            clock: wavegraph_sequencer::Clock::new(numerator, denominator),
            next: 0,
        }
    }

    fn restart(&mut self) {
        self.clock.restart();
        self.next = 0;
    }

    fn set_tempo(&mut self, bpm: u16) {
        self.clock.set_tempo(bpm);
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The tick wraps within the 48-beat display/effect cycle."
    )]
    fn take_tick(&mut self) -> Option<usize> {
        if !self.clock.take_tick() {
            return None;
        }
        let tick = self.next;
        self.next = (tick + 1) % (3 * SUBSTEPS);
        Some(tick % SUBSTEPS)
    }

    fn advance(&mut self, available: usize) -> usize {
        self.clock.advance(available)
    }

    /// Position at the last rendered frame, including its fractional beat.
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "Normalized positions and their fractions stay within 0..256."
    )]
    fn position(&self) -> Position {
        let tick = self.next.wrapping_sub(1) % SUBSTEPS;
        let beat_phase = (tick % 32) * 8 + usize::from(self.clock.last_fraction() >> 2);
        Position {
            step: (tick / 8) as u8,
            beat_phase: beat_phase as u8,
        }
    }

    #[cfg(test)]
    fn tick(&mut self) -> Option<usize> {
        let tick = self.take_tick();
        self.advance(1);
        tick
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct BankPosition {
    pub(crate) slot: Slot,
    pub(crate) bar: u8,
    /// Local sixteenth within this bar. Only the master clock drives FX.
    pub(crate) step: u8,
    pub(crate) house_m7: bool,
}

#[derive(Clone, Copy)]
struct Lane {
    position: BankPosition,
    cursor: Cursor<Step>,
    voice: LaneVoice,
    waiting: bool,
}

#[derive(Clone, Copy)]
struct LaneVoice {
    held: Notes<(), 4>,
    automation: Automation,
    knobs: KnobHolds,
    slide: bool,
    suppressed: Suppressed,
}

impl Lane {
    const EMPTY: Self = Self {
        position: BankPosition {
            slot: Slot::FIRST,
            bar: 0,
            step: 0,
            house_m7: false,
        },
        cursor: Cursor::new(Step::EMPTY),
        voice: LaneVoice {
            held: Notes::EMPTY,
            automation: Automation::EMPTY,
            knobs: KnobHolds::EMPTY,
            slide: false,
            suppressed: Suppressed::EMPTY,
        },
        waiting: false,
    };

    fn start(slot: Slot, house_m7: bool) -> Self {
        Self {
            position: BankPosition {
                slot,
                bar: 0,
                step: 0,
                house_m7,
            },
            ..Self::EMPTY
        }
    }

    fn release(&mut self, route: &mut Route<'_>, cut_tails: bool) -> Result<(), Error> {
        self.voice.release(*self.cursor.edit(), route, cut_tails)
    }

    fn restore(&self, route: &mut Route<'_>) -> Result<(), Error> {
        self.voice.restore(route)
    }

    fn chase(&self, route: &mut Route<'_>) -> Result<(), Error> {
        self.voice.chase(*self.cursor.edit(), route)
    }

    fn read(&mut self, clip: &Clip, enabled: bool, route: &mut Route<'_>) -> Result<(), Error> {
        self.cursor.read(
            &PatternSource { clip, edits: None },
            &mut LanePlayback {
                voice: &mut self.voice,
                route,
                enabled,
                slide_from: None,
            },
        )
    }

    fn advance(
        &mut self,
        source: &PatternSource<'_>,
        enabled: bool,
        route: &mut Route<'_>,
    ) -> Result<(), Error> {
        self.cursor.advance(
            source,
            &mut LanePlayback {
                voice: &mut self.voice,
                route,
                enabled,
                slide_from: None,
            },
        )
    }
}

impl LaneVoice {
    fn release(
        &mut self,
        edited: Step,
        route: &mut Route<'_>,
        cut_tails: bool,
    ) -> Result<(), Error> {
        let part = route.track.assignment.part;
        self.release_notes(route, None)?;
        if cut_tails && part.is_kit() {
            route.graph(Message::Drum(DrumMessage::Stop))?;
        } else if cut_tails && part == Part::Sampler {
            route.graph(Message::Sampler(wavegraph_sampler::PitchedMessage::Stop))?;
        }
        if edited.slide().unwrap_or(self.slide) {
            route.wire(MidiMessage::Control(CC_SLIDE, 0));
        }
        Ok(())
    }

    fn release_notes(
        &mut self,
        route: &mut Route<'_>,
        sustain: Option<&Step>,
    ) -> Result<(), Error> {
        let part = route.track.assignment.part;
        for held in self.held.iter_mut() {
            if let Some(next) = sustain
                && held.is_some_and(|n| next.notes().any(|k| k.number == n.written))
            {
                continue;
            }
            if let Some(n) = held.take() {
                route.wire(MidiMessage::Off(n.written));
                route.graph(part.note_off(n.sounding))?;
            }
        }
        Ok(())
    }

    fn restore(&self, route: &mut Route<'_>) -> Result<(), Error> {
        for (cc, _) in self.automation.values() {
            if let Some(value) = route.track.bass.midi_value(cc, route.track.voice) {
                route.wire(MidiMessage::Control(cc, value));
            }
            if let Some(message) = route.track.bass.restore(cc, route.track.voice) {
                route.graph(Message::Bass(message))?;
            }
        }
        Ok(())
    }

    fn chase(&self, edited: Step, route: &mut Route<'_>) -> Result<(), Error> {
        for (cc, value) in self.automation.values() {
            route.wire(MidiMessage::Control(cc, value));
            if !self.knobs.holds(cc)
                && let Some(message) = bass::midi_parameter(cc, value)
            {
                route.graph(Message::Bass(message))?;
            }
        }
        if route.track.assignment.part == Part::Bass {
            route.wire(MidiMessage::Control(
                CC_SLIDE,
                if edited.slide().unwrap_or(self.slide) {
                    127
                } else {
                    0
                },
            ));
        }
        Ok(())
    }

    fn dispatch(
        &mut self,
        midi: MidiMessage,
        edited: Step,
        enabled: bool,
        route: &mut Route<'_>,
    ) -> Result<(), Error> {
        let part = route.track.assignment.part;
        if let MidiMessage::Control(cc, value) = midi
            && part == Part::Bass
        {
            if cc == CC_SATURATOR_SHAPE {
                // A zero offset gives the knob its full range. Keep the local
                // FX lane off the USB stream sent to an external TB-03.
                self.automation.shape_offset = value.saturating_add(value >> 6);
                return Ok(());
            }
            if cc == CC_SLIDE {
                self.slide = value >= 64;
                if edited.slide().is_some() {
                    return Ok(()); // Chase the factory lane when the generated articulation ends.
                }
            } else {
                self.automation.set(cc, value);
            }
        }
        if !enabled {
            return Ok(());
        }
        route.wire(midi);
        let message = match midi {
            MidiMessage::On(n) if part.is_kit() => part
                .drum(n.number)
                .map(|v| Message::Drum(DrumMessage::Trigger(v, n.velocity))),
            MidiMessage::Off(_) if part.is_kit() => None,
            MidiMessage::On(n) => {
                // A chord needs a fresh pick for each pitch. Only a recorded
                // handoff between single notes can slide a polyphonic guitar.
                let poly = edit::polyphonic(part, route.track.guitar_mode());
                let legato = edited.slide().unwrap_or(self.slide)
                    || (!poly && self.held.iter().any(Option::is_some));
                let slot = if poly {
                    self.held.slot(n.number).ok_or(Error::Capacity)?
                } else {
                    0
                };
                let strike = if part == Part::Guitar
                    || (part == Part::Wavetable
                        && crate::wavetable::is_organ(route.track.voice.waveform))
                {
                    crate::keys::transpose(n, route.track.voice.transpose)
                } else {
                    n
                };
                let sounding = strike.number;
                if let Some(old) = self.held.get(slot)
                    && old.written == n.number
                    && old.sounding != sounding
                    && let Some(pitch) = self.held.release(slot)
                {
                    route.graph(part.note_off(pitch))?;
                }
                self.held.set(
                    slot,
                    HeldNote {
                        written: n.number,
                        sounding,
                        tag: (),
                    },
                );
                Some(part.note_on(strike, legato))
            }
            MidiMessage::Off(n) => self
                .held
                .find(n)
                .and_then(|slot| self.held.release(slot))
                .map(|pitch| part.note_off(pitch)),
            MidiMessage::Control(cc, v) if part == Part::Bass && !self.knobs.holds(cc) => {
                bass::midi_parameter(cc, v).map(Message::Bass)
            }
            MidiMessage::Control(..) => None,
        };
        if let Some(message) = message {
            route.graph(message)?;
        }
        Ok(())
    }
}

struct PatternSource<'a> {
    clip: &'a Clip,
    edits: Option<(&'a Edits, Address, GuitarMode)>,
}

impl Source for PatternSource<'_> {
    type Edit = Step;

    fn event(&self, index: usize) -> Option<clip::Event> {
        let event = self.clip.events.get(index)?;
        Some(clip::Event {
            tick: event.tick(),
            message: event.message(),
        })
    }

    fn edit(&self, step: u16) -> Step {
        self.edits.map_or(Step::EMPTY, |(edits, at, mode)| {
            edits.playing_step(
                Address {
                    bar: u8::try_from(step / 16).unwrap_or(0),
                    step: u8::try_from(step % 16).unwrap_or(0),
                    ..at
                },
                mode,
            )
        })
    }
}

struct LanePlayback<'a, 'b> {
    voice: &'a mut LaneVoice,
    route: &'a mut Route<'b>,
    enabled: bool,
    slide_from: Option<u8>,
}

impl Playback<Step> for LanePlayback<'_, '_> {
    type Error = Error;

    fn begin_step(&mut self, _: clip::Position, previous: &Step, next: &Step) -> Result<(), Error> {
        let part = self.route.track.assignment.part;
        let old_slide = previous.slide().unwrap_or(self.voice.slide);
        let slide = next.slide().unwrap_or(self.voice.slide);
        if self.enabled && part == Part::Bass && old_slide != slide {
            self.route
                .wire(MidiMessage::Control(CC_SLIDE, if slide { 127 } else { 0 }));
        }
        if self.enabled && (next.edited() || previous.tied()) && !part.is_kit() {
            if !previous.edited() {
                for n in self.voice.held.iter().flatten() {
                    self.voice.suppressed.cut(n.written);
                }
            }
            // One remaining voice after a chord need not occupy slot zero.
            // A slide transfers a single gate and must never orphan a chord.
            let mut held = self.voice.held.iter().flatten();
            let mut targets = next.notes();
            if previous.tied()
                && next.slide() == Some(true)
                && let Some(from) = held.next().map(|note| note.written)
                && held.next().is_none()
                && targets.next().is_some_and(|target| target.number != from)
                && targets.next().is_none()
            {
                self.voice.held.clear();
                self.slide_from = Some(from);
            } else {
                // A recorded tie into the same pitch continues its envelope.
                // Retire only the pitches that left the chord at this boundary.
                let sustain = (previous.tied() && next.slide() == Some(false)).then_some(next);
                self.voice.release_notes(self.route, sustain)?;
            }
        }
        Ok(())
    }

    fn original(
        &mut self,
        at: clip::Position,
        edit: &Step,
        message: MidiMessage,
    ) -> Result<(), Error> {
        if self
            .voice
            .suppressed
            .factory(*edit, self.route.track.assignment.part, message, at.phase)
        {
            self.voice
                .dispatch(message, *edit, self.enabled, self.route)?;
        }
        Ok(())
    }

    fn edited(&mut self, at: clip::Position, edit: &Step) -> Result<(), Error> {
        let mut played = *edit;
        if self.route.track.assignment.part == Part::Guitar && self.slide_from.is_none() {
            // An earlier edit or a mode change can remove a slide's source.
            played.notes[0] &= !0x8000;
        }
        for message in edit::events(&played, at.phase) {
            if let MidiMessage::On(n) = message
                && self.voice.held.find(n.number).is_some()
            {
                continue;
            }
            self.voice
                .dispatch(message, played, self.enabled, self.route)?;
        }
        if let Some(note) = self.slide_from.take() {
            // Strike the new note while its gate is open, then pair the outgoing
            // USB note without closing the new internal gate.
            self.route.wire(MidiMessage::Off(note));
        }
        Ok(())
    }
}

type MidiOutput<'a> = dyn FnMut(Channel, Event<MidiMessage>) + 'a;
type StepOutput<'a> = dyn FnMut(usize, u8) -> Result<(), Error> + 'a;

/// One route preserves the MIDI stream for USB and translates it at the assigned graph inlet.
struct Route<'a> {
    frame: usize,
    channel: Channel,
    track: &'a Track,
    graph: &'a mut dyn FnMut(Channel, Event<Message>) -> Result<(), Error>,
    wire: &'a mut MidiOutput<'a>,
}

impl Route<'_> {
    fn graph(&mut self, m: Message) -> Result<(), Error> {
        (self.graph)(self.channel, event(self.frame, m))
    }
    fn wire(&mut self, m: MidiMessage) {
        (self.wire)(
            self.channel,
            Event {
                frame: self.frame,
                port: 0,
                message: m,
            },
        );
    }
}

/// One audio clock for all four independent clip cursors.
#[derive(Clone, Copy)]
pub(super) struct PatternPlayer {
    edits: &'static Edits,
    clock: StepClock,
    frame_clock: u32,
    transport: Transport,
    assignments: [Assignment; CHANNELS],
    guitar_modes: [GuitarMode; CHANNELS],
    enabled: [bool; CHANNELS],
    lanes: [Lane; CHANNELS],
    pub(super) requested: [Slot; CHANNELS],
    pub(super) panel_enabled: [bool; CHANNELS],
    pub(super) jam: song::Jam,
    song_player: song::Player,
    position: Option<Position>,
    pub(super) downbeat: Option<usize>,
}

impl PatternPlayer {
    pub(super) fn transport_changed(&self, transport: Transport) -> bool {
        self.transport.generation != transport.generation
    }

    pub(super) fn new(rate: (u32, u32)) -> Self {
        Self {
            edits: &EDITS,
            clock: StepClock::new(rate.0, rate.1),
            frame_clock: 0,
            transport: Transport::INITIAL,
            assignments: Navigation::INITIAL.rack.assignments,
            guitar_modes: [GuitarMode::Slide; CHANNELS],
            enabled: [false; CHANNELS],
            lanes: [Lane::EMPTY; CHANNELS],
            requested: [Slot::FIRST; CHANNELS],
            panel_enabled: [true; CHANNELS],
            jam: song::Jam::INITIAL,
            song_player: song::Player::default(),
            position: None,
            downbeat: None,
        }
    }

    pub(super) fn position(&self) -> Option<Position> {
        self.position
    }

    /// Phase at the first frame of the upcoming block, before the player advances.
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "32 substeps per beat; the scaled division is bounded by one beat plus one sample"
    )]
    pub(super) fn effect_phase(
        &self,
        transport: Transport,
        clock: wavegraph_fx::BeatClock,
    ) -> Option<u32> {
        if !transport.playing() {
            return None;
        }
        if self.transport_changed(transport) {
            return Some(0);
        }
        let c = &self.clock;
        let tick = (c.next + 3 * SUBSTEPS - 1) % (3 * SUBSTEPS);
        let (phase, threshold) = c.clock.phase();
        let fine = (u64::from(phase) << 27) / u64::from(threshold);
        let fraction = ((tick as u64 % 32) << 27) + fine;
        Some(clock.phase(
            (tick / 32) as u32 + (fraction >> 32) as u32,
            fraction as u32,
        ))
    }

    pub(super) fn banks(&self) -> [BankPosition; CHANNELS] {
        self.lanes.each_ref().map(|lane| lane.position)
    }

    pub(super) fn song_progress(&self) -> song::Progress {
        self.song_player.progress
    }

    pub(super) fn automation(&self, channel: Channel) -> Option<Automation> {
        let i = channel.index();
        (self.transport.playing() && self.enabled[i] && self.assignments[i].part == Part::Bass)
            .then(|| {
                let voice = &self.lanes[i].voice;
                voice.knobs.effective(voice.automation)
            })
    }

    pub(super) fn hold_knob(&mut self, channel: Channel, knob: bass::Knob, frames: u32) {
        self.lanes[channel.index()]
            .voice
            .knobs
            .turn(knob, self.frame_clock.wrapping_add(frames));
    }

    pub(super) fn render(
        &mut self,
        frames: usize,
        transport: Transport,
        tracks: &[Track; CHANNELS],
        enabled: [bool; CHANNELS],
        mut emit: impl FnMut(Channel, Event<Message>) -> Result<(), Error>,
        mut wire: impl FnMut(Channel, Event<MidiMessage>),
    ) -> Result<(), Error> {
        self.render_steps(
            frames,
            transport,
            tracks,
            enabled,
            &mut emit,
            (&mut wire, &mut |_, _| Ok(())),
        )
    }

    // Normal playback and missed-block recovery share this tick decoder.
    #[inline(never)]
    pub(super) fn render_steps(
        &mut self,
        frames: usize,
        transport: Transport,
        tracks: &[Track; CHANNELS],
        available: [bool; CHANNELS],
        emit: &mut dyn FnMut(Channel, Event<Message>) -> Result<(), Error>,
        (wire, step): (&mut MidiOutput<'_>, &mut StepOutput<'_>),
    ) -> Result<(), Error> {
        self.downbeat = None;
        if frames == 0 {
            return Ok(());
        }
        let restart = self.transport_changed(transport);
        self.song_player.setup(&self.jam, transport, restart);
        let scene = self.song_player.override_scene(&self.jam);
        let mut requested = scene.map_or(self.requested, song::slots);
        let mut mask = scene.map_or(self.panel_enabled, song::Scene::enabled);
        let mut enabled = available;
        for (lane, on) in enabled.iter_mut().zip(mask) {
            *lane &= on;
        }
        for channel in Channel::ALL {
            let i = channel.index();
            let mut route = Route {
                frame: 0,
                channel,
                track: &tracks[i],
                graph: emit,
                wire,
            };
            let changed = self.assignments[i] != tracks[i].assignment;
            // Switching the string bank clears its voices. Retire the clip's
            // ownership and pair the USB releases without rewinding its clock.
            let guitar_mode = tracks[i].guitar_mode();
            let switched =
                tracks[i].assignment.part == Part::Guitar && self.guitar_modes[i] != guitar_mode;
            self.guitar_modes[i] = guitar_mode;
            let lane = &mut self.lanes[i];
            if self.transport.playing()
                && self.enabled[i]
                && (restart || changed || switched || !enabled[i])
            {
                route.wire(MidiMessage::Control(123, 0));
                if changed {
                    route.wire(MidiMessage::Control(CC_SLIDE, 0));
                } else {
                    lane.release(&mut route, true)?;
                    lane.restore(&mut route)?;
                }
            }
            if restart || changed || !transport.playing() {
                let knobs = lane.voice.knobs;
                *lane = Lane::start(requested[i], tracks[i].uses_house_patterns());
                if !changed && transport.playing() {
                    lane.voice.knobs = knobs;
                }
                lane.waiting = changed && !restart && transport.playing();
            } else if enabled[i] && !self.enabled[i] {
                lane.chase(&mut route)?;
            }
            self.assignments[i] = tracks[i].assignment;
        }
        if restart {
            self.clock.restart();
        }
        self.enabled = enabled;
        self.transport = transport;
        self.clock.set_tempo(transport.bpm);
        if !transport.playing() {
            self.song_player.verify_active(&self.jam, requested, mask);
            self.position = None;
            return Ok(());
        }
        let mut frame = 0;
        while frame < frames {
            // Hand back any expired dials before this frame's clip events.
            // A CC at the same frame therefore has the last word.
            let mut limit = frames.saturating_sub(frame);
            for (i, lane) in self.lanes.iter_mut().enumerate() {
                let voice = &mut lane.voice;
                voice.knobs.advance(self.frame_clock, &mut limit, |knob| {
                    let parameter = knob.parameter();
                    if enabled[i]
                        && let Some(value) = voice.automation.get(parameter.cc())
                        && let Some(message) = bass::midi_parameter(parameter.cc(), value)
                    {
                        emit(Channel::ALL[i], event(frame, Message::Bass(message)))?;
                    }
                    Ok(())
                })?;
            }
            if let Some(tick) = self.clock.take_tick() {
                if tick.is_multiple_of(8) {
                    step(frame, u8::try_from(tick / 8).map_err(|_| Error::Capacity)?)?;
                }
                if tick.is_multiple_of(16 * 8) && self.downbeat.is_none() {
                    self.downbeat = Some(frame);
                }
                let downbeat = tick.is_multiple_of(usize::from(BAR));
                if downbeat
                    && let Some(next) = self.song_player.downbeat(&self.jam, || {
                        song::scene(self.requested, self.panel_enabled)
                    })
                {
                    requested = song::slots(next);
                    mask = next.enabled();
                }
                for channel in Channel::ALL {
                    let i = channel.index();
                    let lane = &mut self.lanes[i];
                    let part = tracks[i].assignment.part;
                    let mut route = Route {
                        frame,
                        channel,
                        track: &tracks[i],
                        graph: emit,
                        wire,
                    };
                    if downbeat {
                        let on = available[i] && mask[i];
                        if on != enabled[i] {
                            if on && lane.position.slot == requested[i] {
                                lane.chase(&mut route)?;
                            } else if !on {
                                route.wire(MidiMessage::Control(123, 0));
                                lane.release(&mut route, true)?;
                                lane.restore(&mut route)?;
                            }
                            enabled[i] = on;
                        }
                    }
                    if lane.waiting && !downbeat {
                        continue;
                    }
                    let mut clip =
                        lane.position
                            .slot
                            .factory_clip(part, channel, lane.position.house_m7);
                    let end = lane.cursor.tick() == clip.length();
                    let wrap = end
                        || (tick.is_multiple_of(usize::from(clip::STEP_TICKS))
                            && self.edits.loop_due(
                                part,
                                channel,
                                lane.position,
                                lane.cursor.tick(),
                            ));
                    let house_m7 = tracks[i].uses_house_patterns();
                    let switch = downbeat
                        && (lane.position.slot != requested[i]
                            || lane.position.house_m7 != house_m7);
                    if wrap || switch || lane.waiting {
                        // The factory boundary may carry final releases. An
                        // earlier boundary can have attacks for the omitted
                        // step, so retire the held notes without reading it.
                        if end {
                            lane.read(&clip, enabled[i], &mut route)?;
                        }
                        if enabled[i] && !lane.waiting {
                            lane.release(&mut route, false)?;
                            if switch {
                                route.wire(MidiMessage::Control(123, 0));
                                lane.restore(&mut route)?;
                            }
                        }
                        // A short loop can wrap between bar lines. Keep the
                        // sounding slot and bank together until launch.
                        let (slot, house_m7) = if switch {
                            (requested[i], house_m7)
                        } else {
                            (lane.position.slot, lane.position.house_m7)
                        };
                        // Controllers latch across repeats of the same MIDI clip.
                        let controls = if wrap && !switch {
                            lane.voice.automation
                        } else {
                            Automation::EMPTY
                        };
                        // A pattern change replaces the CCs, but the same
                        // instrument still belongs to the performer's hands.
                        let knobs = lane.voice.knobs;
                        *lane = Lane::start(slot, house_m7);
                        lane.voice.knobs = knobs;
                        lane.voice.automation = controls;
                        clip =
                            lane.position
                                .slot
                                .factory_clip(part, channel, lane.position.house_m7);
                    }
                    lane.position.bar =
                        u8::try_from(lane.cursor.tick() / BAR).map_err(|_| Error::Capacity)?;
                    lane.position.step = u8::try_from(lane.cursor.tick() % BAR / clip::STEP_TICKS)
                        .map_err(|_| Error::Capacity)?;
                    let source = PatternSource {
                        clip: &clip,
                        edits: Some((
                            self.edits,
                            Address {
                                house_m7: lane.position.house_m7,
                                channel,
                                part,
                                slot: lane.position.slot,
                                bar: lane.position.bar,
                                step: 0,
                            },
                            self.guitar_modes[i],
                        )),
                    };
                    lane.advance(&source, enabled[i], &mut route)?;
                }
            }
            let delta = self.clock.advance(limit);
            frame = frame.saturating_add(delta);
            self.frame_clock = self
                .frame_clock
                .wrapping_add(u32::try_from(delta).map_err(|_| Error::Capacity)?);
        }
        self.enabled = enabled;
        if self.song_player.progress.active.is_some() {
            self.song_player.verify_active(
                &self.jam,
                self.lanes.each_ref().map(|lane| lane.position.slot),
                mask,
            );
        }
        self.position = Some(self.clock.position());
        Ok(())
    }
}

fn event(frame: usize, message: Message) -> Event<Message> {
    Event {
        frame,
        port: 0,
        message,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DrumMessage {
    Trigger(Voice, u8),
    Controls808(wavegraph_808::Controls),
    Decay909([u8; 3]),
    Tune909(u32),
    Levels([u8; 6]),
    Stop,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum DrumLamp {
    #[default]
    Off,
    Tail,
    Strike,
}

pub(super) const DECAY_909: u8 = 55;

/// Prepare both factory kits outside the audio interrupt. Each assignment takes
/// an independent copy of just its selected kit into the channel's player.
pub(super) struct DrumKits {
    tr808: wavegraph_808::Tr808,
    tr909: Tr909<'static>,
    flash_frames: u32,
}

impl DrumKits {
    pub(super) fn new(rate: (u32, u32)) -> Self {
        Self {
            tr808: wavegraph_808::Tr808::new(rate.0, rate.1).expect("808 clock"),
            tr909: crate::assets::tr909(rate, DECAY_909).expect("909 clock and PCM"),
            flash_frames: rate.0.checked_div(rate.1).expect("nonzero kit clock") / 16,
        }
    }

    pub(super) fn assign(&self, part: Part) -> DrumMachine {
        let kit = match part {
            Part::Tr808 => Kit::Tr808(self.tr808),
            Part::Tr909 => Kit::Tr909(self.tr909),
            _ => unreachable!("only drum assignments use a kit"),
        };
        DrumMachine {
            kit,
            frame: 0,
            struck_at: [0; 6],
            flash_frames: self.flash_frames,
        }
    }
}

#[derive(Clone, Copy)]
enum Kit {
    Tr808(wavegraph_808::Tr808),
    Tr909(Tr909<'static>),
}

pub(super) fn voice808(voice: Voice) -> wavegraph_808::Voice {
    wavegraph_patterns::bank::Kit::Tr808.lanes(wavegraph_808::Voice::ALL)[voice as usize]
}

impl Kit {
    fn voice_active(&self, voice: Voice) -> bool {
        match self {
            Self::Tr808(kit) => kit.voice_active(voice808(voice)),
            Self::Tr909(kit) => kit.voice_active(voice),
        }
    }

    fn send(&mut self, message: DrumMessage) {
        match (self, message) {
            (Self::Tr808(kit), DrumMessage::Trigger(voice, velocity)) => {
                kit.trigger(voice808(voice), velocity);
            }
            (Self::Tr808(kit), DrumMessage::Controls808(c)) => {
                kit.send(wavegraph_808::Message::Controls(c))
            }
            (Self::Tr808(kit), DrumMessage::Stop) => kit.send(wavegraph_808::Message::Stop),
            (Self::Tr808(kit), DrumMessage::Levels(levels)) => {
                for (voice, level) in wavegraph_808::Voice::ALL.into_iter().zip(levels) {
                    kit.set_gain(voice, level);
                }
            }
            (Self::Tr909(kit), DrumMessage::Levels(levels)) => {
                for (voice, level) in Voice::ALL.into_iter().zip(levels) {
                    kit.set_gain(voice, level);
                }
            }
            (Self::Tr909(kit), DrumMessage::Trigger(voice, _)) => kit.trigger(voice),
            (Self::Tr909(kit), DrumMessage::Stop) => kit.stop(),
            (Self::Tr909(kit), DrumMessage::Decay909(decay)) => kit.set_decay(decay),
            (Self::Tr909(kit), DrumMessage::Tune909(bits)) => {
                kit.apply_setting(wavegraph_909::Setting::KickTuneHz(f32::from_bits(bits)));
            }
            (Self::Tr909(_), DrumMessage::Controls808(_))
            | (Self::Tr808(_), DrumMessage::Decay909(_) | DrumMessage::Tune909(_)) => (),
        }
    }
}

/// Both kits use the graph's frame-stamped transport and publish their own lamps.
#[derive(Clone, Copy)]
pub(super) struct DrumMachine {
    kit: Kit,
    frame: u32,
    struck_at: [u32; 6],
    flash_frames: u32,
}

impl DrumMachine {
    // SAFETY: FM-1 startup copies the drum kernel into executable SRAM.
    #[cfg_attr(
        target_os = "none",
        unsafe(link_section = ".data.wavegraph_audio"),
        inline(never)
    )]
    fn render(&mut self, out: &mut [I24], key: &mut [I24]) {
        match &mut self.kit {
            Kit::Tr808(kit) => kit.render_mix_kick(out, key),
            Kit::Tr909(kit) => kit.render_driven_mix(out, key, [136, 176, 90, 90, 90]),
        }
    }
}

impl Process<Message, I24> for DrumMachine {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal, Port::Signal, Port::Message]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        let (mix, key) = cx.outputs.split_at_mut(1);
        let mut start = 0;
        for event in cx.events {
            if let Message::Drum(message) = event.message {
                // Deliver simultaneous strikes in order before advancing either
                // kit. The zero-length gap between them needs no render call.
                if start != event.frame {
                    self.render(
                        &mut mix[0][start..event.frame],
                        &mut key[0][start..event.frame],
                    );
                }
                self.kit.send(message);
                if let DrumMessage::Trigger(voice, _) = message {
                    self.struck_at[voice as usize] = self.frame.wrapping_add(
                        u32::try_from(event.frame).expect("frame within one audio block"),
                    );
                }
                start = event.frame;
            }
        }
        if start != cx.frames {
            self.render(&mut mix[0][start..cx.frames], &mut key[0][start..cx.frames]);
        }
        if let Some(last) = cx.frames.checked_sub(1) {
            self.frame = self
                .frame
                .wrapping_add(u32::try_from(cx.frames).expect("one audio block"));
            let lamps = Voice::ALL.map(|voice| {
                if !self.kit.voice_active(voice) {
                    DrumLamp::Off
                } else if self.frame.wrapping_sub(self.struck_at[voice as usize])
                    <= self.flash_frames
                {
                    DrumLamp::Strike
                } else {
                    DrumLamp::Tail
                }
            });
            let _ = (cx.emit)(Event {
                frame: last,
                port: 2,
                message: Message::DrumLamps(lamps),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use wavegraph_303::Message as BassMessage;
    extern crate alloc;

    use super::*;
    use alloc::vec::Vec;

    fn playing() -> Transport {
        let mut transport = Transport::INITIAL;
        transport.toggle();
        transport
    }

    #[test]
    fn loop_end_is_local_to_the_clip_and_keeps_the_whole_grid_editable() {
        let edits = Edits::new();
        let mut seq = Sequencer::INITIAL;
        let part = Part::Sampler;
        let channel = Channel::Three;
        seq.channel = channel;
        let steps = || edits.loop_steps(part, channel, Slot::FIRST, false);
        assert_eq!(steps(), 64);
        seq.toggle_page();
        seq.turn_length(&edits, part, false, i8::MIN);
        assert_eq!(steps(), 1);
        assert_eq!(seq.save, save::SaveStatus::Clean);
        assert!(!edits.has_changes());
        let revision = seq.edit_revision;
        seq.turn_length(&edits, part, false, -1);
        assert_eq!(seq.edit_revision, revision);
        assert_eq!(edits.loop_steps(part, channel, Slot::FIRST, true), 64);
        assert_eq!(edits.loop_steps(part, Channel::Two, Slot::FIRST, false), 64);
        assert!(edits.loop_steps(part, channel, Slot::at(1), false) >= 16);

        seq.step_edit();
        seq.turn_bar(part, false, -1);
        seq.turn_cursor(-1);
        let at = seq.edit_address(part, false, None).expect("final step");
        assert_eq!((at.bar, at.step), (3, 15));
        let note = Note {
            number: 61,
            velocity: 93,
        };
        assert!(edits.write(at, note, false));
        seq.step_edit();
        seq.turn_length(&edits, part, false, i8::MAX);
        assert_eq!(steps(), 64);
        assert_eq!(edits.step(at).notes().next(), Some(note));
    }

    #[test]
    fn local_wrap_releases_before_retrigger_and_record_uses_the_local_step() {
        let channel = Channel::Three;
        let part = Part::Sampler;
        let edits = Box::leak(Box::new(Edits::new()));
        let mut seq = Sequencer::INITIAL;
        seq.channel = channel;
        seq.toggle_page();
        seq.turn_length(edits, part, false, 19 - 64);
        let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        tracks[channel.index()] = Track::factory(channel, Assignment::new(part));
        // 3200 Hz at 150 BPM gives 320 frames per sixteenth. The sampler's
        // four-bar break still has an open gate at our 19-step boundary.
        let mut player = PatternPlayer::new((3200, 1));
        player.edits = edits;
        let render = |player: &mut PatternPlayer, frames| {
            let mut notes = Vec::new();
            player
                .render(
                    frames,
                    Transport {
                        bpm: 150,
                        ..playing()
                    },
                    &tracks,
                    [false, false, true, false],
                    |_, _| Ok(()),
                    |ch, event| {
                        assert_eq!(ch, channel);
                        match event.message {
                            MidiMessage::On(n) => notes.push((event.frame, n.number, true)),
                            MidiMessage::Off(n) => notes.push((event.frame, n, false)),
                            _ => (),
                        }
                    },
                )
                .expect("host sink");
            notes
        };
        assert_eq!(render(&mut player, 19 * 320), [(0, 60, true)]);
        let last = player.banks()[channel.index()];
        assert_eq!((last.bar, last.step), (1, 2));
        assert_eq!(render(&mut player, 321), [(0, 60, false), (0, 60, true)]);
        let pos = player.position().expect("playing");
        let bank = player.banks()[channel.index()];
        assert_eq!((pos.step, bank.bar, bank.step), (20, 0, 1));
        seq.record();
        let at = seq
            .edit_address(part, false, Some((pos, bank)))
            .expect("REC");
        assert_eq!((at.bar, at.step), (0, 1));

        // Shorten behind the head partway through a sixteenth. Finish that
        // step, then wrap within this block without resetting global time.
        seq.record();
        seq.turn_length(edits, part, false, -18);
        assert_eq!(
            render(&mut player, 320),
            [(319, 60, false), (319, 60, true)]
        );
        assert_eq!(player.position().expect("playing").step, 21);
        assert_eq!(player.banks()[channel.index()].step, 0);
    }

    #[test]
    fn a_short_loop_excludes_the_factory_attack_on_its_end_tick() {
        let mut seq = Sequencer::INITIAL;
        let edits = Box::leak(Box::new(Edits::new()));
        let tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        let clip = Slot::FIRST.clip(Part::Bass, Channel::One);
        // Acid Groove plays A2 on step seven. Stopping after six steps
        // must play only the opening note at the wrap, even on MIDI out.
        assert!(clip.events.iter().any(|e| e.tick() == 6 * clip::STEP_TICKS
            && matches!(e.message(), MidiMessage::On(n) if n.number == 45)));
        seq.toggle_page();
        seq.turn_length(edits, Part::Bass, false, i8::MIN);
        seq.turn_length(edits, Part::Bass, false, 5);
        let mut player = PatternPlayer::new((3200, 1));
        player.edits = edits;
        let mut hits = Vec::new();
        player
            .render(
                6 * 320 + 1,
                Transport {
                    bpm: 150,
                    ..playing()
                },
                &tracks,
                [true, false, false, false],
                |_, _| Ok(()),
                |_, event| {
                    if let MidiMessage::On(n) = event.message
                        && event.frame.is_multiple_of(6 * 320)
                    {
                        hits.push(n.number);
                    }
                },
            )
            .expect("host sink");
        assert_eq!(hits, [38, 38]);
    }

    #[test]
    fn sampler_pattern_one_retriggers_the_break_on_each_four_bar_downbeat() {
        use wavegraph_sampler::PitchedMessage;

        let channel = Channel::Three;
        let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        let track = &mut tracks[channel.index()];
        assert_eq!(track.assignment.part, Part::Tr808);
        *track = Track::factory(channel, Assignment::new(Part::Sampler));
        assert_eq!(track.voice.sample_name(), b"AMEN BRK ");
        let mut player = PatternPlayer::new((24_000_000, 544));
        let mut events = Vec::new();
        for start in (0..700_000).step_by(128) {
            player
                .render(
                    128,
                    playing(),
                    &tracks,
                    [false, false, true, false],
                    |ch, event| {
                        if ch == channel {
                            match event.message {
                                Message::Sampler(PitchedMessage::NoteOn(note)) => {
                                    events.push((start + event.frame, note.number, true))
                                }
                                Message::Sampler(PitchedMessage::NoteOff(note)) => {
                                    events.push((start + event.frame, note, false))
                                }
                                _ => (),
                            }
                        }
                        Ok(())
                    },
                    |_, _| (),
                )
                .expect("host event sink");
        }
        // ceil(n * 16 beats * 60 s/min * (24 MHz / 544) / 122 BPM).
        assert_eq!(
            events,
            [
                (0, 60, true),
                (347_156, 60, false),
                (347_156, 60, true),
                (694_311, 60, false),
                (694_311, 60, true)
            ]
        );
    }

    #[test]
    fn house_patterns_keep_the_whole_sampled_chord_in_d_minor() {
        let part = Part::Sampler;
        let channel = Channel::Three;
        for (_, slot) in Slot::KEYS {
            let clip = slot.factory_clip(part, channel, true);
            assert_eq!(clip.bars, slot.clip(part, channel).bars);
            for root in clip.pitches {
                for interval in [0, 3, 7, 10] {
                    assert!([2, 4, 5, 7, 9, 10, 0].contains(&((root + interval) % 12)));
                }
            }
        }
        let clip = Slot::FIRST.factory_clip(part, channel, true);
        assert!(matches!(clip.events[0].message(), MidiMessage::On(n) if n.number == 62));
        assert!(
            clip.events
                .windows(2)
                .any(|pair| pair[0].tick() == pair[1].tick()
                    && matches!(
                        (pair[0].message(), pair[1].message()),
                        (MidiMessage::On(_), MidiMessage::On(_))
                    ))
        );
    }

    #[test]
    fn house_organ_releases_the_struck_root_after_a_transpose_edit() {
        use wavegraph_wavetable::Message as Wave;
        let channel = Channel::Two;
        let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        tracks[channel.index()].reassign(channel, Assignment::new(Part::Wavetable));
        let mut player = PatternPlayer::new((3200, 1));
        let mut notes = Vec::new();
        for (detents, frames) in [(0, 1), (12, 1_200)] {
            tracks[channel.index()].turn_select(detents);
            player
                .render(
                    frames,
                    playing(),
                    &tracks,
                    [false, true, false, false],
                    |_, event| {
                        if let Message::Wavetable(msg) = event.message {
                            notes.push(msg);
                        }
                        Ok(())
                    },
                    |_, _| (),
                )
                .expect("unbounded host sink");
        }
        assert!(matches!(
            notes.as_slice(),
            [
                Wave::NoteOn { note: 38, .. },
                Wave::NoteOff(38),
                Wave::NoteOn { note: 50, .. },
                ..
            ]
        ));
    }

    #[test]
    fn a_local_wrap_does_not_launch_a_queued_house_bank_early() {
        let channel = Channel::Three;
        let i = channel.index();
        let part = Part::Sampler;
        let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        tracks[i] = Track::factory(channel, Assignment::new(part));
        let edits = Box::leak(Box::new(Edits::new()));
        assert!(edits.adjust_loop(part, channel, Slot::FIRST, false, 3 - 64));
        let mut player = PatternPlayer::new((3200, 1));
        player.edits = edits;
        let transport = Transport {
            bpm: 150,
            ..playing()
        };
        let mut render = |frames, sample, slot| {
            tracks[i].voice.waveform = sample;
            player.requested[i] = slot;
            player
                .render(
                    frames,
                    transport,
                    &tracks,
                    [false, false, true, false],
                    |_, _| Ok(()),
                    |_, _| (),
                )
                .expect("unbounded host sink");
            player.banks()[i]
        };
        // Sixteenths last 320 frames. Five short loops finish before
        // the next master bar, which begins on frame 5120.
        render(1, 0, Slot::FIRST);
        let next = Slot::at(1);
        let before = render(5119, crate::assets::HOUSE_M7, next);
        assert_eq!(
            (before.slot, before.house_m7, before.step),
            (Slot::FIRST, false, 0)
        );
        let after = render(1, crate::assets::HOUSE_M7, next);
        assert_eq!((after.slot, after.house_m7, after.step), (next, true, 0));
    }

    #[test]
    fn selecting_the_stab_releases_the_break_and_starts_on_d_at_the_next_bar() {
        let channel = Channel::Three;
        let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        tracks[channel.index()] = Track::factory(channel, Assignment::new(Part::Sampler));
        let mut player = PatternPlayer::new((3200, 1));
        let transport = Transport {
            bpm: 150,
            ..playing()
        }; // 5120 frames per bar
        let mut notes = Vec::new();
        for (offset, frames, sample) in [(0, 1, 0), (1, 5120, crate::assets::HOUSE_M7)] {
            tracks[channel.index()].voice.waveform = sample;
            player
                .render(
                    frames,
                    transport,
                    &tracks,
                    [false, false, true, false],
                    |_, _| Ok(()),
                    |ch, event| {
                        if ch == channel {
                            match event.message {
                                MidiMessage::On(n) => {
                                    notes.push((offset + event.frame, n.number, true))
                                }
                                MidiMessage::Off(n) => notes.push((offset + event.frame, n, false)),
                                _ => (),
                            }
                        }
                    },
                )
                .expect("host event sink");
        }
        assert_eq!(notes, [(0, 60, true), (5120, 60, false), (5120, 62, true)]);
    }

    fn render(
        player: &mut PatternPlayer,
        frames: usize,
        transport: Transport,
        enabled: [bool; 4],
    ) -> Vec<(Channel, Event<Message>)> {
        let mut events = Vec::new();
        player
            .render(
                frames,
                transport,
                &Track::rack(Navigation::SYNTH_RACK.rack.assignments),
                enabled,
                |track, event| {
                    events.push((track, event));
                    Ok(())
                },
                |_, _| (),
            )
            .expect("unbounded host event sink");
        events
    }

    #[test]
    fn rec_targets_the_sounding_bank_and_step_mode_targets_the_cursor() {
        let mut seq = Sequencer::INITIAL;
        let next = Slot::KEYS[2].1;
        seq.choose(Part::Bass, next);
        seq.record();
        assert!(seq.transport.playing());
        let sounding = (
            Position {
                step: 51,
                beat_phase: 0,
            },
            BankPosition {
                house_m7: false,
                slot: Slot::FIRST,
                bar: 1,
                step: 3,
            },
        );
        let address = |slot, bar, step| Address {
            house_m7: false,
            channel: Channel::One,
            part: Part::Bass,
            slot,
            bar,
            step,
        };
        assert_eq!(
            seq.edit_address(Part::Bass, false, Some(sounding)),
            Some(address(Slot::FIRST, 1, 3))
        );
        assert_eq!(
            seq.edit_address(Part::Bass, false, None),
            Some(address(next, 0, 0))
        );
        seq.record();
        assert!(seq.transport.playing());
        assert_eq!(seq.edit_address(Part::Bass, false, Some(sounding)), None);
        seq.step_edit();
        seq.turn_cursor(-1);
        assert_eq!(
            seq.edit_address(Part::Bass, false, Some(sounding)),
            Some(address(next, 0, 15))
        );
        seq.turn_cursor(1);
        assert_eq!(seq.cursor, 0);
        assert!(seq.back());
        assert_eq!(seq.page, Some(SeqPage::Pattern));
    }

    #[test]
    fn select_follows_the_displayed_kit_and_resumes_from_a_black_key() {
        for part in [Part::Tr808, Part::Tr909] {
            let mut seq = Sequencer::INITIAL;
            seq.step_edit();
            seq.turn_cursor(7);
            let initial = seq;
            for &voice in part.pads() {
                assert_eq!(seq.drum_row(part), Some(voice));
                seq.turn_drum_editor(part, 1, 0);
            }
            assert_eq!(seq, initial);

            // A black key sets the same voice the encoder starts from.
            seq.drum_voice = Voice::ClosedHat;
            seq.turn_drum_editor(part, 1, 0);
            assert_eq!(seq.drum_row(part), Some(Voice::OpenHat));
            seq.turn_drum_editor(part, -1, 0);
            assert_eq!(seq.drum_row(part), Some(Voice::ClosedHat));
            seq.turn_drum_editor(part, 0, 1);
            seq.turn_drum_editor(part, -3, 0);
            assert_eq!(seq.drum_row(part), None);
            seq.turn_drum_editor(part, 0, -1);
            assert_eq!(seq.drum_row(part), Some(Voice::ClosedHat));
            seq.turn_drum_editor(part, if part == Part::Tr808 { -2 } else { -3 }, 0);
            assert_eq!(seq, initial);
        }
    }

    #[test]
    fn kit_rows_edit_the_selected_bar_during_playback_and_yield_to_pads_and_rec() {
        let edits = Edits::new();
        let part = Part::Tr808;
        let mut seq = Sequencer::INITIAL;
        seq.channel = Channel::Three;
        let slot = Slot::KEYS
            .into_iter()
            .skip(1)
            .map(|(_, slot)| slot)
            .find(|slot| slot.clip(part, seq.channel).bars > 1)
            .expect("a multibar drum slot");
        seq.choose(part, slot);
        seq.step_edit();
        seq.turn_drum_editor(part, 2, 0);
        assert_eq!(seq.drum_row(part), Some(Voice::ClosedHat));
        seq.turn_bar(part, false, 1);
        seq.transport.toggle();
        let clip = slot.clip(part, seq.channel);
        for step in [2, 6, 10, 14] {
            let at = Address {
                part,
                channel: seq.channel,
                slot,
                bar: 1,
                step,
                house_m7: false,
            };
            let before = edits.has_hit(&clip, at, Some(Voice::ClosedHat));
            assert!(
                seq.toggle_drum_step(&edits, part, step, 97, false, &song::Song::INITIAL)
                    .is_none()
            );
            assert_eq!(seq.cursor, step);
            assert_eq!(edits.has_hit(&clip, at, Some(Voice::ClosedHat)), !before);
            assert!(!edits.step(Address { bar: 0, ..at }).edited());
            assert!(
                !edits
                    .step(Address {
                        slot: Slot::FIRST,
                        ..at
                    })
                    .edited()
            );
        }
        let revision = seq.edit_revision;
        seq.turn_drum_editor(part, 0, 1);
        assert_eq!(seq.drum_row(part), None);
        seq.toggle_drum_step(&edits, part, 0, 110, false, &song::Song::INITIAL);
        seq.turn_drum_editor(part, 0, -1);
        assert_eq!(seq.drum_row(Part::Bass), None);
        seq.save = save::SaveStatus::Saving;
        seq.toggle_drum_step(&edits, part, 0, 110, false, &song::Song::INITIAL);
        seq.save = save::SaveStatus::Clean;
        seq.record();
        assert_eq!(seq.page, Some(SeqPage::Record));
        assert_eq!(seq.drum_row(part), None);
        seq.toggle_drum_step(&edits, part, 0, 110, false, &song::Song::INITIAL);
        assert_eq!(seq.cursor, 14);
        assert_eq!(seq.edit_revision, revision);
    }

    #[test]
    fn live_909_burst_fits_an_edited_step_with_alternate_drum_pitches() -> Result<(), Error> {
        use crate::instrument::RoutedEvents;
        use wavegraph_dsp::midi::Note;

        let channel = Channel::Four;
        let track = &mut Track::rack(Navigation::INITIAL.rack.assignments)[channel.index()];
        let edits = Edits::new();
        let at = Address {
            house_m7: false,
            channel,
            part: Part::Tr909,
            slot: Slot::FIRST,
            bar: 0,
            step: 0,
        };
        let note = |number| Note {
            number,
            velocity: 100,
        };
        for pitch in [39, 46, 51] {
            assert!(edits.write(at, note(pitch), false));
        }
        let step = edits.step(at);
        let mut events = RoutedEvents::new();
        for _ in 0..8 {
            track
                .drum_hits_mut()
                .expect("kit")
                .panel
                .push(Voice::Kick, 82);
        }
        for _ in 0..32 {
            track
                .drum_hits_mut()
                .expect("kit")
                .midi
                .push(Voice::Snare, 88);
        }
        track
            .drum_hits_mut()
            .expect("kit")
            .panel
            .append_since(0, &mut events)?;
        track
            .drum_hits_mut()
            .expect("kit")
            .midi
            .append_since(0, &mut events)?;
        let mut lane = Lane::EMPTY;
        let mut route = Route {
            frame: 0,
            channel,
            track,
            graph: &mut |_, event| events.push(event).map_err(|_| Error::Capacity),
            wire: &mut |_, _| {},
        };
        // Six simultaneous imported pitches use three 909 voices. The panel
        // edits on the other three voices leave every imported strike audible.
        for pitch in [35, 36, 38, 40, 42, 44] {
            let msg = MidiMessage::On(note(pitch));
            if lane.voice.suppressed.factory(step, Part::Tr909, msg, 0) {
                lane.voice
                    .dispatch(msg, *lane.cursor.edit(), true, &mut route)?;
            }
        }
        for msg in edit::events(&step, 0) {
            lane.voice
                .dispatch(msg, *lane.cursor.edit(), true, &mut route)?;
        }
        assert_eq!(events.len(), 49);
        Ok(())
    }

    #[test]
    fn edited_notes_loop_with_velocity_and_releases_while_other_lanes_keep_playing() {
        use alloc::boxed::Box;
        use wavegraph_dsp::midi::Note;
        let edits = Box::leak(Box::new(Edits::new()));
        let slot = Slot::KEYS[2].1; // a single bar
        let addr = |channel, part| Address {
            house_m7: false,
            channel,
            part,
            slot,
            bar: 0,
            step: 0,
        };
        let note = |number, velocity| Note { number, velocity };
        let bass = addr(Channel::One, Part::Bass);
        let kit = addr(Channel::Four, Part::Tr909);
        let played = crate::keys::Piano::<1>::new()
            .press(bass.channel, Assignment::new(bass.part), note(53, 79))
            .expect("leftmost 303 key");
        assert!(edits.write(bass, played, false));
        assert!(edits.write(kit, note(51, 88), false));
        assert!(edits.write(kit, note(36, 90), true));
        let mut player = PatternPlayer::new((3200, 1));
        player.requested = [slot; 4];
        player.edits = edits;
        let mut transport = playing();
        transport.bpm = 150; // 40 frames/tick, 5120 frames/bar
        let mut wire = Vec::new();
        let mut graph = Vec::new();
        let tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        let mut block = |player: &mut PatternPlayer, frames, start| {
            player
                .render(
                    frames,
                    transport,
                    &tracks,
                    [true; 4],
                    |c, mut e| {
                        e.frame += start;
                        graph.push((c, e));
                        Ok(())
                    },
                    |c, mut e| {
                        e.frame += start;
                        wire.push((c, e));
                    },
                )
                .expect("host sink")
        };
        block(&mut player, 1, 0);
        assert!(edits.write(bass, note(92, 114), false));
        block(&mut player, 5200, 1);
        for (frame, message) in [
            (0, MidiMessage::On(note(41, 79))),
            (240, MidiMessage::Off(41)),
            (5120, MidiMessage::On(note(92, 114))),
        ] {
            assert!(
                wire.iter()
                    .any(|(c, e)| *c == Channel::One && e.frame == frame && e.message == message)
            );
        }
        assert!(graph.iter().any(|(c, e)| *c == Channel::Four
            && e.frame == 5120
            && e.message == Message::Drum(DrumMessage::Trigger(Voice::Ride, 88))));
        assert!(!graph.iter().any(|(c, e)| *c == Channel::Four
            && e.frame == 0
            && matches!(
                e.message,
                Message::Drum(DrumMessage::Trigger(Voice::Kick, _))
            )));
        let factory = slot
            .clip(Part::Tr909, Channel::Four)
            .events
            .iter()
            .filter(|e| e.tick() == 0);
        for n in factory.filter_map(|e| match e.message() {
            MidiMessage::On(n) if !matches!(n.number, 35 | 36 | 51) => Some(n),
            _ => None,
        }) {
            assert!(wire.iter().any(|(c, e)| *c == Channel::Four
                && e.frame == 0
                && e.message == MidiMessage::On(n)));
        }
        assert!(
            wire.iter()
                .any(|(c, e)| *c == Channel::Two && matches!(e.message, MidiMessage::On(_)))
        );
    }

    #[test]
    fn panel_browses_four_tracks_and_edits_one_global_bpm() {
        let mut seq = Sequencer::INITIAL;
        assert_eq!(seq.enabled, [true; 4]);
        seq.channel.turn(-1);
        assert_eq!(seq.channel, Channel::Four);
        seq.toggle_track(seq.channel);
        assert!(!seq.enabled[3]);
        seq.turn_bar(Part::Bass, false, -1);
        assert_eq!(seq.bar, 3);
        seq.turn(1, 127);
        assert_eq!(seq.transport.bpm, 122);
        seq.toggle_page();
        seq.turn(0, 127);
        assert_eq!(seq.transport.bpm, 122);
        seq.turn(1, 2);
        assert_eq!(seq.transport.bpm, 124);
        seq.transport.toggle();
        seq.turn_bar(Part::Bass, false, 1);
        assert_eq!(seq.bar, 3);
        seq.turn(0, -128);
        assert_eq!(seq.transport.bpm, 30);
        for _ in 0..3 {
            seq.turn(0, 127);
        }
        assert_eq!(seq.transport.bpm, 300);
        assert!(seq.back());
        assert!(!seq.back());
        assert_eq!(seq.page, Some(SeqPage::Pattern));
        seq.toggle_page();
        assert_eq!(seq.page, None);
        assert!(seq.transport.playing());
    }

    #[test]
    fn jam_returns_to_its_entry_point_and_leaves_tempo_alone() {
        let mut seq = Sequencer::INITIAL;
        seq.open_jam_from_home();
        seq.turn(0, 17);
        assert_eq!(seq.page, Some(SeqPage::Jam));
        assert_eq!(seq.transport.bpm, 122);
        seq.turn(1, 0);
        assert_eq!(seq.page, Some(SeqPage::Take));
        assert!(seq.back());
        assert_eq!(seq.page, Some(SeqPage::Jam));
        assert!(!seq.back());
        assert_eq!(seq.page, None);
        seq.toggle_page();
        seq.turn(2, 0);
        assert_eq!(seq.page, Some(SeqPage::Jam));
        assert!(seq.back());
        assert_eq!(seq.page, Some(SeqPage::Pattern));
        seq.open_jam_from_home();
        seq.turn(-1, 0);
        assert_eq!(seq.page, Some(SeqPage::Tempo));
        seq.turn(1, 0);
        assert!(seq.back());
        assert_eq!(seq.page, Some(SeqPage::Pattern));
    }

    #[test]
    fn rational_substeps_and_gates_do_not_drift_at_the_fm1_clock() {
        let mut clock = StepClock::new(24_000_000, 544);
        clock.set_tempo(137);
        let mut frame = 0_u64;
        for n in 0..1025_u64 {
            let tick = loop {
                if let Some(tick) = clock.tick() {
                    break tick;
                }
                frame += 1;
            };
            assert_eq!(frame, (n * 360_000_000).div_ceil(137 * 544 * 8));
            assert_eq!(
                tick,
                usize::try_from(n).expect("small tick index") % SUBSTEPS
            );
            frame += 1;
        }
    }

    #[test]
    fn quarter_note_phase_keeps_time_across_tempo_edits() {
        let mut clock = StepClock::new(48_000, 1);
        clock.set_tempo(120);
        let mut beat_units = 0_u32;
        for frame in 0..64_000 {
            if frame == 9000 {
                clock.set_tempo(180);
            }
            let tick = clock.tick();
            let expected = u8::try_from(beat_units * 256 / 48_000).expect("one quarter note");
            assert_eq!(clock.position().beat_phase, expected);
            if tick.is_some_and(|tick| tick % 32 == 0) {
                assert_eq!(clock.position().beat_phase, 0);
            }
            beat_units = (beat_units + if frame < 9000 { 2 } else { 3 }) % 48_000;
        }
    }

    #[test]
    fn three_beat_sweep_crosses_pattern_wrap_and_restarts_with_transport() {
        use wavegraph_fx::{BeatClock, BeatDivision};
        let mut transport = Transport {
            bpm: 120,
            ..playing()
        };
        let mut clock = BeatClock {
            beats: BeatDivision::from_ratio(3, 1).expect("three beats"),
            bpm: transport.bpm,
        };
        let mut player = PatternPlayer::new((8000, 1));
        assert_eq!(player.effect_phase(transport, clock), Some(0));
        render(&mut player, 16 * 4000, transport, [false; 4]);
        assert_eq!(
            player.effect_phase(transport, clock),
            Some(clock.phase(16, 0))
        );
        transport.bpm = 60;
        clock.bpm = transport.bpm;
        render(&mut player, 4000, transport, [false; 4]);
        assert_eq!(
            player.effect_phase(transport, clock),
            Some(clock.phase(16, 1 << 31))
        );
        transport.toggle();
        assert_eq!(player.effect_phase(transport, clock), None);
        transport.toggle();
        assert_eq!(player.effect_phase(transport, clock), Some(0));
    }

    #[test]
    fn dma_partition_does_not_move_notes_gates_or_automation() {
        fn collect(blocks: &[usize]) -> Vec<(Channel, Event<Message>)> {
            let mut player = PatternPlayer::new((24_000_000, 544));
            let mut result = Vec::new();
            let mut offset = 0;
            let mut block = 0;
            while offset < 200_000 {
                let size = blocks[block % blocks.len()].min(200_000 - offset);
                for (track, mut event) in render(&mut player, size, playing(), [true; 4]) {
                    event.frame += offset;
                    result.push((track, event));
                }
                offset += size;
                block += 1;
            }
            result
        }
        assert_eq!(collect(&[128]), collect(&[65, 1, 209, 93]));
    }

    #[test]
    fn a_parked_lane_respects_a_knob_hold_across_clock_wrap() {
        let mut player = PatternPlayer::new((48_000, 1));
        let on = [false, false, true, false];
        let channel = Channel::Three;
        render(&mut player, 1, playing(), on);
        let cutoff = wavegraph_303::Parameter::Cutoff;
        let value = player
            .automation(channel)
            .expect("bass")
            .get(cutoff.cc())
            .expect("cutoff");

        // Park for a skipped block, then chase the other CCs. No new
        // automation tick is due before this short hold ends.
        player.frame_clock = u32::MAX - 100;
        player.hold_knob(channel, bass::Knob::Cutoff, 256);
        render(&mut player, 128, playing(), [false; 4]);
        let chase = render(&mut player, 128, playing(), on);
        assert!(
            !chase
                .iter()
                .any(|(_, event)| matches!(event.message, Message::Bass(BassMessage::CutoffHz(_))))
        );
        assert_eq!(
            player.automation(channel).expect("bass").get(cutoff.cc()),
            None
        );
        assert_eq!(
            render(&mut player, 1, playing(), on),
            [(channel, event(0, Message::Bass(cutoff.message(value))))]
        );
    }

    #[test]
    fn outgoing_slides_keep_the_gate_and_the_following_step_releases_it() {
        let mut player = PatternPlayer::new((48_000, 1));
        let transport = Transport {
            bpm: 120,
            ..playing()
        };
        let events = render(&mut player, 49_000, transport, [false, false, true, false]);
        let notes: Vec<_> = events
            .into_iter()
            .filter_map(|(_, e)| match e.message {
                Message::Bass(BassMessage::NoteOn {
                    note,
                    accent,
                    slide,
                }) => Some((e.frame, Some((note, accent, slide)))),
                Message::Bass(BassMessage::NoteOff(_)) => Some((e.frame, None)),
                _ => None,
            })
            .collect();
        assert!(notes.contains(&(36_000, Some((45, false, false)))));
        assert!(notes.contains(&(42_000, Some((48, false, true)))));
        assert!(
            !notes
                .iter()
                .any(|&(frame, note)| (36_000..42_000).contains(&frame) && note.is_none())
        );
        assert!(notes.contains(&(45_750, None)));
        assert!(notes.contains(&(0, Some((38, true, false)))));
    }

    #[test]
    fn factory_808_fills_the_909_rests_and_both_303s_play_their_own_slides() {
        let kit_steps = |part| {
            let mut steps = [0_u8; 64];
            for &e in Slot::FIRST.clip(part, Channel::Three).events {
                if let MidiMessage::On(n) = e.message() {
                    let drum = part.drum(n.number).expect("supported kit voice");
                    steps[usize::from(e.tick() / 8)] |= 1 << drum as usize;
                }
            }
            steps
        };
        let fills = kit_steps(Part::Tr808);
        let main = kit_steps(Part::Tr909);
        for (a, b) in fills.iter().zip(main) {
            assert!(*a == 0 || b == 0);
        }
        assert_eq!(
            Part::Tr808
                .pads()
                .iter()
                .map(|v| fills
                    .iter()
                    .filter(|mask| **mask & (1 << *v as usize) != 0)
                    .count())
                .collect::<Vec<_>>(),
            [4, 4, 6, 3, 0, 1]
        );

        let mut player = PatternPlayer::new((48_000, 1));
        let mut slides = Vec::new();
        player
            .render(
                48_000,
                Transport {
                    bpm: 120,
                    ..playing()
                },
                &Track::rack(Navigation::INITIAL.rack.assignments),
                [true; CHANNELS],
                |channel, event| {
                    if let Message::Bass(BassMessage::NoteOn {
                        note, slide: true, ..
                    }) = event.message
                    {
                        slides.push((channel, event.frame, note));
                    }
                    Ok(())
                },
                |_, _| (),
            )
            .expect("unbounded host event sink");
        assert_eq!(
            slides,
            [(Channel::Two, 36_000, 65), (Channel::One, 42_000, 48)]
        );
    }

    #[test]
    fn each_drum_voice_plays_in_at_least_two_factory_slots() {
        fn check<V: Copy + Eq + core::fmt::Debug>(
            part: Part,
            channel: Channel,
            voices: &[V],
            from_midi_note: fn(u8) -> Option<V>,
        ) {
            for &voice in voices {
                let slots = Slot::KEYS
                    .iter()
                    .filter(|(_, slot)| {
                        slot.clip(part, channel).events.iter().any(|event| {
                            matches!(event.message(), MidiMessage::On(n) if from_midi_note(n.number) == Some(voice))
                        })
                    })
                    .count();
                assert!(slots >= 2, "{part:?} {voice:?} plays in {slots} slots");
            }
        }

        use wavegraph_808::Voice as Drum808;
        check(
            Part::Tr808,
            Channel::Three,
            &Drum808::ALL,
            Drum808::from_midi_note,
        );
        check(
            Part::Tr909,
            Channel::Four,
            &Voice::ALL,
            Voice::from_midi_note,
        );
    }

    #[test]
    fn factory_drums_repeat_only_the_four_house_voices() {
        use wavegraph_909::Voice::{Clap, ClosedHat, Kick, Snare};
        let mut player = PatternPlayer::new((48_000, 1));
        let events = render(
            &mut player,
            384_000,
            Transport {
                bpm: 120,
                ..playing()
            },
            [false, false, false, true],
        );
        let hits: Vec<_> = events
            .into_iter()
            .filter_map(|(_, e)| match e.message {
                Message::Drum(DrumMessage::Trigger(v, _)) => Some((e.frame, v)),
                _ => None,
            })
            .collect();
        let mut expected = Vec::new();
        for beat in 0..16 {
            let start = beat * 24_000;
            expected.push((start, Kick));
            if beat % 2 == 1 {
                expected.extend([(start, Snare), (start, Clap)]);
            }
            expected.push((start + 12_000, ClosedHat));
        }
        assert_eq!(hits, expected);
    }

    #[test]
    fn stop_mute_and_fast_restart_release_only_owned_sequence_gates() {
        let mut player = PatternPlayer::new((48_000, 1));
        let play = Transport {
            bpm: 120,
            ..playing()
        };
        render(&mut player, 1, play, [false, true, true, true]);
        let muted = render(&mut player, 128, play, [false, true, false, false]);
        assert!(
            muted
                .iter()
                .any(|(_, event)| event.message == Message::Bass(BassMessage::NoteOff(38)))
        );
        assert!(
            muted
                .iter()
                .any(|(_, event)| event.message == Message::Drum(DrumMessage::Stop))
        );
        assert_eq!(player.automation(Channel::Three), None);
        let mut restart = play;
        restart.toggle();
        restart.toggle();
        let events = render(&mut player, 1, restart, [false, true, true, true]);
        assert_eq!(
            player.position(),
            Some(Position {
                step: 0,
                beat_phase: 0
            })
        );
        assert!(events.iter().any(|(_, event)| matches!(
            event.message,
            Message::Bass(BassMessage::NoteOn { note: 38, .. })
        )));
        restart.toggle();
        let stopped = render(&mut player, 128, restart, [false, true, true, true]);
        assert_eq!(player.position(), None);
        assert_eq!(player.automation(Channel::Three), None);
        assert!(
            stopped
                .iter()
                .any(|(_, event)| event.message == Message::Bass(BassMessage::NoteOff(38)))
        );
        assert!(render(&mut player, 128, restart, [true; 4]).is_empty());
    }

    #[test]
    fn releasing_an_automated_filter_envelope_restores_both_encoder_values() -> Result<(), Error> {
        use wavegraph_303::Parameter;
        let track = Track::new(Assignment::new(Part::Bass));
        let mut edited = track;
        edited.turn_knobs([0, 0, 1, -1]);
        let retained = [
            BassMessage::EnvOctaves(28.0 / 12.0),
            BassMessage::DecaySeconds(0.5),
        ];
        let mut heard = Vec::new();
        let mut route = Route {
            channel: Channel::One,
            frame: 0,
            track: &track,
            graph: &mut |_, event| {
                heard.push(event.message);
                Ok(())
            },
            wire: &mut |_, _| {},
        };
        let mut lane = Lane::EMPTY;
        let controls = [(Parameter::EnvMod, 27), (Parameter::Decay, 96)];
        for (p, cc_value) in controls {
            lane.voice.dispatch(
                MidiMessage::Control(p.cc(), cc_value),
                Step::EMPTY,
                true,
                &mut route,
            )?;
        }
        route.track = &edited;
        for setting in retained {
            assert!(!lane.voice.automation.permits_panel(setting));
        }
        lane.restore(&mut route)?;
        assert_eq!(
            heard,
            [
                Message::Bass(Parameter::EnvMod.message(27)),
                Message::Bass(Parameter::Decay.message(96)),
                Message::Bass(retained[0]),
                Message::Bass(retained[1]),
            ]
        );
        Ok(())
    }

    #[test]
    fn bass_lane_chases_external_delay_controls_after_skipped_frames() -> Result<(), Error> {
        let tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        let mut lane = Lane::EMPTY;
        let mut wire = Vec::new();
        let mut route = Route {
            frame: 0,
            channel: Channel::One,
            track: &tracks[Channel::One.index()],
            graph: &mut |_, _| unreachable!("external delay has no graph parameter"),
            wire: &mut |_, event| wire.push(event.message),
        };
        // A clip can change the same knob several times while the lane is parked.
        for (cc, value) in [(18, 10), (19, 20), (18, 42)] {
            lane.voice.dispatch(
                MidiMessage::Control(cc, value),
                *lane.cursor.edit(),
                false,
                &mut route,
            )?;
        }
        lane.chase(&mut route)?;
        assert_eq!(
            wire,
            [
                MidiMessage::Control(18, 42),
                MidiMessage::Control(19, 20),
                MidiMessage::Control(CC_SLIDE, 0)
            ]
        );
        Ok(())
    }

    #[test]
    fn original_acid_filter_and_drive_follow_the_four_bar_sweep() {
        let clip = Slot::FIRST.clip(Part::Bass, Channel::One);
        let mut controls = Automation::EMPTY;
        let mut cursor = 0;
        for (segment, (hz, res, drive)) in [
            (180., 0.76, 12.),
            (380., 0.88, 18.),
            (1200., 0.94, 27.),
            (300., 0.80, 15.),
            (220., 0.74, 14.),
            (620., 0.89, 22.),
            (1800., 0.93, 28.),
            (540., 0.84, 20.),
        ]
        .into_iter()
        .enumerate()
        {
            while let Some(e) = clip.events.get(cursor)
                && usize::from(e.tick()) <= segment * 64
            {
                if let MidiMessage::Control(cc, value) = e.message() {
                    controls.set(cc, value);
                }
                cursor += 1;
            }
            let parameter =
                |cc| bass::midi_parameter(cc, controls.get(cc).expect("automated lane"));
            assert!(
                matches!(parameter(74), Some(BassMessage::CutoffHz(v)) if (v-hz).abs() <= hz * 0.021)
            );
            assert!(
                matches!(parameter(71), Some(BassMessage::Resonance(v)) if (v-res).abs() < 0.004)
            );
            assert!(
                matches!(parameter(17), Some(BassMessage::Overdrive(v)) if (v-drive / 36.0).abs() < 0.005)
            );
        }
    }

    #[test]
    fn every_bank_key_has_a_distinct_clip_and_reassignment_recalls_the_slot() {
        let mut seq = Sequencer::INITIAL;
        assert_eq!(Slot::KEYS.map(|(key, _)| key), crate::keys::STEP_KEYS);
        assert_eq!(
            Slot::KEYS.map(|(_, slot)| slot.number()),
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]
        );
        for (part, channel) in Part::ALL
            .into_iter()
            .map(|part| (part, Channel::One))
            .chain([(Part::Bass, Channel::Two)])
        {
            let mut previous = Vec::new();
            for (_, slot) in Slot::KEYS {
                let clip = slot.clip(part, channel);
                assert!(!clip.pitches.is_empty());
                if part.is_kit() {
                    assert!(clip.pitches.iter().all(|&note| part.drum(note).is_some()));
                }
                assert!(!previous.contains(&clip.events));
                previous.push(clip.events);
            }
        }
        seq.choose(Part::Bass, Slot::KEYS[7].1);
        seq.choose(Part::Tr808, Slot::KEYS[1].1);
        assert_eq!(seq.slot(Channel::One, Part::Bass).number(), 8);
        assert_eq!(seq.slot(Channel::One, Part::Tr808).number(), 2);
        assert_eq!(seq.slot(Channel::Two, Part::Bass), Slot::FIRST);
    }

    #[test]
    fn queue_commits_at_the_same_audio_frame_across_tracks_and_other_phrases_continue() {
        let mut player = PatternPlayer::new((1000, 1));
        let tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        let play = Transport {
            bpm: 120,
            ..playing()
        };
        let tick = |p: &mut PatternPlayer, frames| {
            let mut wire = Vec::new();
            p.render(
                frames,
                play,
                &tracks,
                [true; 4],
                |_, _| Ok(()),
                |c, e| wire.push((c, e)),
            )
            .expect("host sink");
            wire
        };
        tick(&mut player, 1);
        player.requested[0] = Slot::KEYS[1].1;
        player.requested[2] = Slot::KEYS[2].1;
        tick(&mut player, 999);
        player.requested[0] = Slot::KEYS[6].1;
        player.requested[2] = Slot::FIRST; // cancel the pending drum switch
        tick(&mut player, 999);
        assert!(player.banks().iter().all(|b| b.slot == Slot::FIRST));
        let events = tick(&mut player, 2);
        assert!(events.iter().any(|(c, e)| *c == Channel::One
            && e.frame == 1
            && e.message == MidiMessage::Control(123, 0)));
        assert_eq!(player.banks().map(|b| b.slot.number()), [7, 1, 1, 1]);
        assert_eq!(player.banks().map(|b| b.bar), [0, 1, 1, 1]);
        player.requested[1] = Slot::KEYS[1].1;
        player.requested[2] = Slot::KEYS[7].1;
        tick(&mut player, 2000);
        assert_eq!(player.banks().map(|b| b.slot.number()), [7, 2, 8, 1]);
        assert_eq!(player.banks().map(|b| b.bar), [1, 0, 0, 2]);
        tick(&mut player, 2000);
        assert_eq!(player.banks().map(|b| b.bar), [0, 1, 0, 3]);
    }

    #[test]
    fn a_full_event_sink_is_an_explicit_failure() {
        let mut player = PatternPlayer::new((44_100, 1));
        assert_eq!(
            player.render(
                128,
                playing(),
                &Track::rack(Navigation::SYNTH_RACK.rack.assignments),
                [true; 4],
                |_, _| Err(Error::Capacity),
                |_, _| ()
            ),
            Err(Error::Capacity)
        );
    }

    #[test]
    fn mixed_909_and_sidechain_match_the_individual_voices() {
        let mut drums = DrumKits::new((44_100, 1)).assign(Part::Tr909);
        let Kit::Tr909(mut reference) = drums.kit else {
            unreachable!()
        };
        let mut levels = [64_u8; 6];
        for (strikes, frames) in [
            (&Voice::ALL[..], 0),
            (&[Voice::ClosedHat][..], 1),
            (&[][..], 63),
            (&[Voice::OpenHat, Voice::Clap][..], 64),
            (&[Voice::Kick, Voice::Snare][..], 65),
            (&[][..], 257),
            (&[Voice::ClosedHat, Voice::Ride][..], 128),
        ] {
            if frames == 64 {
                levels = [48, 96, 0, 32, 88, 127];
                drums.kit.send(DrumMessage::Levels(levels));
            }
            for &voice in strikes {
                drums.kit.send(DrumMessage::Trigger(voice, 127));
                reference.trigger(voice);
            }
            let mut mix = [I24::default(); 257];
            let mut key = mix;
            drums.render(&mut mix[..frames], &mut key[..frames]);
            for (sample, sidechain) in mix.iter().zip(&key).take(frames) {
                let [kick, drums @ ..] = reference.next_voices();
                let kick_gain = i32::from(levels[0]) * 4;
                let mut sum = wavegraph_909::BassDrum::parallel_drive(kick) * kick_gain;
                for ((pcm, gain), trim) in drums
                    .into_iter()
                    .zip(&levels[1..])
                    .zip([136, 176, 90, 90, 90])
                {
                    sum += (i32::from(pcm) * i32::from(*gain) * trim) >> 6;
                }
                assert_eq!(sample.inner(), sum.clamp(-(1 << 23), (1 << 23) - 1));
                assert_eq!(sidechain.inner(), i32::from(kick) * kick_gain);
            }
        }
    }

    #[test]
    fn drum_trigger_and_stop_obey_the_shared_frame_offsets() {
        let mut drums = DrumKits::new((44_100, 1)).assign(Part::Tr909);
        let mut out = [I24::default(); 256];
        let mut kick = out;
        drums.process(&mut ProcessContext {
            frames: 256,
            inputs: &[],
            outputs: &mut [&mut out, &mut kick],
            events: &[
                // The last message on each frame determines whether the kick plays.
                event(11, Message::Drum(DrumMessage::Stop)),
                event(11, Message::Drum(DrumMessage::Trigger(Voice::Kick, 127))),
                event(100, Message::Drum(DrumMessage::Trigger(Voice::Kick, 127))),
                event(100, Message::Drum(DrumMessage::Stop)),
            ],
            emit: &mut Err,
        });
        for signal in [&out, &kick] {
            assert!(
                signal[..11]
                    .iter()
                    .chain(&signal[100..])
                    .all(|sample| sample.inner() == 0)
            );
            assert!(signal[11..100].iter().any(|sample| sample.inner() != 0));
        }
    }
}
