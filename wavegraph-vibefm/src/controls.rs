//! Map the SDK's buttons, relative encoders, MIDI, and touch to the rack.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Input is bounded to four channels, their control banks, and native 480 by 320 coordinates"
)]
use crate::{
    guitar::{Drag as GuitarDrag, Page as GuitarPage, last_preset},
    held::HeldNotes,
    hoover::Page as HooverPage,
    instrument::Instrument,
    link::{Meters, Settings},
    output::BASS_TRACKS,
    panel::{drums, guitar, hoover, mixer, supersaw, synth},
    performance::Bank,
    sequence::{
        PatternPage,
        page::{Hit, Tool},
    },
    supersaw::Patch as SawPatch,
    synth::{Page as SynthPage, Patch},
};
use wavegraph_303::{
    FactoryPreset, Message, Parameter,
    ui::{dial, touch},
};
use wavegraph_core::midi::Note;
use wavegraph_sequencer::Shuffle;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Page {
    Sound,
    Mix,
    Contours,
    Perform(Bank),
    Seq,
    Help,
}

/// Browsing changes only the highlight. No program, gate, or sequencer
/// changes until SHIFT is released or an explicit choice is made.
#[derive(Clone, Copy)]
pub(crate) struct Picker {
    pub(crate) choice: Instrument,
    pub(crate) held: bool,
}

#[derive(Clone, Copy)]
enum Drag {
    Dial(dial::Drag<usize>),
    Bass(Parameter),
    Drum(usize),
    Gain(usize),
    Fader(usize),
    Synth(usize),
    Hoover(usize),
    Guitar(GuitarDrag),
    Saw(usize),
    Perform(usize),
    Contour(usize),
}

pub(crate) use vibefm::RawEvent as Event;
const NOTE: u8 = 9;
const BUTTON: u8 = 3;
const ENCODER: u8 = 4;
const MIDI: u8 = 5;
const TRANSPORT: u8 = 8;
const TOUCH: u8 = 16;
const SAVE: u8 = 18;
pub(crate) struct Controls {
    pub(crate) picker: Option<Picker>,
    other_kit: [drums::DrumPanel; 4],
    pub(crate) settings: Settings,
    pub(crate) automation: [[u8; Parameter::ALL.len()]; 4],
    pub(crate) patterns: PatternPage,
    pub(crate) page: Page,
    pub(crate) channel: usize,
    pub(crate) row: [u8; 4],
    pub(crate) synth_page: [SynthPage; 4],
    pub(crate) hoover_page: [HooverPage; 4],
    pub(crate) hoover_preset: [u8; 4],
    pub(crate) guitar_page: [GuitarPage; 4],
    pub(crate) guitar_preset: [u8; 4],
    pub(crate) saw_page: [SynthPage; 4],
    pub(crate) saw_preset: [u8; 4],
    pub(crate) overlay: u8,
    pub(crate) edit_revision: u32,
    notes: HeldNotes,
    // Keep the channels of the last physical phrase after key-up so
    // unrelated MIDI panic messages cannot cancel a latched keyboard.
    arp_sources: u16,
    attacks: u16,
    pub(crate) shift: bool,
    fractions: [f32; 7],
    drag: Option<Drag>,
    last_y: i32,
    save_requested: bool,
    pub(crate) before_help: Page,
}
fn moved(value: u8, delta: i32, max: u8) -> u8 {
    u8::try_from(
        i32::from(value)
            .saturating_add(delta)
            .clamp(0, i32::from(max)),
    )
    .expect("bounded control")
}
impl Controls {
    pub(crate) fn instrument(&self, ch: usize) -> Instrument {
        self.patterns.instrument(ch)
    }

    pub(crate) fn synth_patch(&self, ch: usize) -> Patch {
        if self.instrument(ch) == Instrument::Poly {
            self.settings.poly[ch]
        } else {
            self.settings.synth[ch]
        }
    }

    fn patch_mut(&mut self, ch: usize) -> &mut Patch {
        if self.instrument(ch) == Instrument::Poly {
            &mut self.settings.poly[ch]
        } else {
            &mut self.settings.synth[ch]
        }
    }

    /// Apply the engine, its controls, and its sequencer bank in one
    /// publication. The strip retains its mixer state and track identity.
    pub(crate) fn assign(&mut self, ch: usize, next: Instrument) {
        if self.instrument(ch) == next {
            return;
        }
        if ch == self.channel {
            self.notes.clear();
            self.attacks = self.attacks.wrapping_add(1);
            self.drag = None;
            self.fractions.fill(0.);
        }
        self.settings.notes[ch] = crate::link::LiveGate::default();
        self.settings.keys[ch] = [None; crate::poly::VOICES];
        for hit in &mut self.settings.hits[ch] {
            hit.1 = 0;
        }
        if self.settings.note_route.source() == Some(BASS_TRACKS[ch]) {
            self.settings.note_route.bind(None);
        }
        self.automation[ch].fill(u8::MAX);
        if !next.is_melodic() && self.settings.kits[ch].model != next.model(ch) {
            core::mem::swap(&mut self.settings.kits[ch], &mut self.other_kit[ch]);
        }
        self.patterns.assign(ch, next);
        self.settings.performance.release(ch);
        if ch == self.channel && self.page == Page::Contours {
            self.navigate(Page::Sound);
        }
        self.edit_pattern();
    }

    fn open_picker(&mut self, held: bool) {
        self.picker = Some(Picker {
            choice: self.instrument(self.channel),
            held,
        });
        self.drag = None;
        self.overlay = 0;
        self.patterns.end();
        self.edit_pattern();
        self.fractions.fill(0.);
    }

    fn close_picker(&mut self, load: bool) {
        if let Some(picker) = self.picker.take() {
            self.fractions.fill(0.);
            if load {
                self.assign(self.channel, picker.choice);
            }
        }
    }

    pub(crate) fn labels(&self) -> [&'static core::ffi::CStr; 6] {
        if self.picker.is_some() {
            [c"", c"CANCEL", c"", c"", c"", c"LOAD"]
        } else {
            [
                c"OUT",
                c"SOUND",
                match self.settings.performance.solo {
                    Some(ch) => [c"SOLO 1", c"SOLO 2", c"SOLO 3", c"SOLO 4"][ch],
                    None => c"MIX",
                },
                c"MUTE",
                self.fifth_label(),
                self.sixth_label(),
            ]
        }
    }
    pub(crate) fn take_save_request(&mut self) -> bool {
        core::mem::take(&mut self.save_requested)
    }

    pub(crate) fn sixth_label(&self) -> &'static core::ffi::CStr {
        if self.page == Page::Seq
            && self.instrument(self.channel).is_polyphonic()
            && !self.patterns.tools
        {
            if self.patterns.editing_notes() {
                c"GRID"
            } else {
                c"NOTES"
            }
        } else {
            c"SEQ"
        }
    }

    pub(crate) fn fifth_label(&self) -> &'static core::ffi::CStr {
        match self.page {
            Page::Perform(bank) => {
                return if bank == Bank::Arp && !self.instrument(self.channel).is_melodic() {
                    c""
                } else if self.settings.performance.get(self.channel, bank).on {
                    c"BYPASS"
                } else {
                    c"ENABLE"
                };
            }
            Page::Contours => return c"PANEL",
            Page::Mix => return c"FX",
            _ => {}
        }
        if self.page == Page::Seq {
            if self.patterns.tools {
                c"STEPS"
            } else {
                c"TOOLS"
            }
        } else if self.instrument(self.channel) == Instrument::Tb303 {
            c"ROW"
        } else if self.instrument(self.channel).is_melodic() {
            c"PAGE"
        } else {
            c"HIT"
        }
    }
    pub(crate) fn new() -> Self {
        let settings = Settings::new();
        Self {
            picker: None,
            other_kit: settings
                .kits
                .map(|k| drums::DrumPanel::initial(if k.model == 2 { 3 } else { 2 })),
            settings,
            automation: [[u8::MAX; Parameter::ALL.len()]; 4],
            patterns: PatternPage::default(),
            page: Page::Sound,
            channel: 0,
            row: [0; 4],
            synth_page: [SynthPage::Tone; 4],
            hoover_page: [HooverPage::Main; 4],
            hoover_preset: [0; 4],
            guitar_page: [GuitarPage::Wave; 4],
            guitar_preset: [0; 4],
            saw_page: [SynthPage::Tone; 4],
            saw_preset: [0; 4],
            overlay: 0,
            edit_revision: 0,
            notes: HeldNotes::new(),
            arp_sources: 0,
            attacks: 0,
            shift: false,
            fractions: [0.; 7],
            drag: None,
            last_y: 0,
            save_requested: false,
            before_help: Page::Sound,
        }
    }
    pub(crate) fn live_note(&self) -> Option<(u8, u8)> {
        self.notes.active()
    }

    fn step_pads(&self) -> bool {
        self.page == Page::Seq && !(self.patterns.recording && self.settings.transport.playing())
    }

    /// In step mode each light follows its selected lane. While overdubbing
    /// a kit, only the six playable drum pads should invite a strike.
    pub(crate) fn pad_light(&self, pad: u8, head: Option<u8>) -> (u32, f32) {
        use wavegraph_ui::palette::rack;
        if self.page != Page::Seq || self.picker.is_some() {
            return (0, 0.);
        }
        let ch = self.channel;
        if !self.step_pads() {
            return if self.instrument(ch).is_melodic() || pad < 6 {
                (rack::PEAK, 0.5)
            } else {
                (0, 0.)
            };
        }
        let cursor = self.patterns.cursor(ch);
        let step = cursor / 16 * 16 + pad;
        if head == Some(step) {
            (rack::LIVE, 1.)
        } else if let Some(hit) = self.patterns.cell(ch, step, self.patterns.voice(ch)) {
            let color = if hit.note.velocity >= 100 {
                rack::HOT
            } else {
                rack::LEVEL
            };
            (color, 0.25 + 0.75 * f32::from(hit.note.velocity) / 127.)
        } else if step == cursor {
            (rack::MUTED, 0.25)
        } else {
            (0, 0.)
        }
    }
    fn publish_note(&mut self) {
        let instrument = self.instrument(self.channel);
        if instrument.is_polyphonic() && self.notes.active().is_none() {
            self.patterns.keys_released(self.channel);
            self.edit_pattern();
        }
        if instrument.is_melodic() {
            self.settings.keys[self.channel] = self.notes.keys();
            self.settings.notes[self.channel] = crate::link::LiveGate {
                note: self
                    .notes
                    .active()
                    .map(|(number, velocity)| Note { number, velocity }),
                phrase: self.attacks,
                silence: false,
            };
        }
    }
    fn navigate(&mut self, page: Page) {
        if self.page == Page::Seq && self.page != page {
            if self.patterns.editing_notes() {
                self.patterns.toggle_notes(self.channel);
            }
            self.patterns.end();
            self.patterns.tools = false;
            self.patterns.recording = false;
        }
        self.page = page;
        if page == Page::Contours && self.instrument(self.channel) != Instrument::Tb303 {
            self.page = Page::Sound;
        }
        self.fractions.fill(0.);
        self.drag = None;
    }
    fn channel(&mut self, ch: usize) {
        if ch != self.channel && ch < 4 {
            self.settings.performance.release(self.channel);
            self.arp_sources = 0;
            if self.page == Page::Contours && self.instrument(ch) != Instrument::Tb303 {
                self.navigate(Page::Sound);
            }
            self.notes.clear();
            self.publish_note();
            self.channel = ch;
            self.patterns.channel_changed();
            self.patterns.recording = false;
            self.edit_pattern();
            self.overlay = 24;
            self.drag = None;
            self.fractions.fill(0.);
        }
    }
    fn run(&mut self, playing: bool) {
        if self.settings.transport.playing() != playing {
            self.settings.transport.toggle();
            self.patterns.end();
        }
        if !playing {
            self.patterns.end();
            self.patterns.recording = false;
            self.edit_pattern();
            self.notes.clear();
            self.publish_note();
            self.settings.panic = self.settings.panic.wrapping_add(1);
            for hit in self.settings.hits.iter_mut().flatten() {
                hit.1 = 0;
            }
        }
    }
    fn strike(&mut self, voice: usize, velocity: u8) {
        let hit = &mut self.settings.hits[self.channel][voice];
        *hit = (hit.0.wrapping_add(1), velocity);
    }
    fn note(&mut self, event: &Event, meters: &Meters) {
        let [chan, source, _] = event.midi;
        if event.id > 127 || !event.value.is_finite() {
            return;
        }
        let down = event.down != 0 && event.value > 0.;
        let seq = self.page == Page::Seq;
        let live = self.patterns.recording && self.settings.transport.playing();
        let pad = (source == 1)
            .then(|| event.id.checked_sub(36))
            .flatten()
            .filter(|p| *p < 16);
        if seq
            && let Some(pad) = pad
            && !down
        {
            self.patterns.release(self.channel, pad);
            self.edit_pattern();
        }
        if !down {
            if self.instrument(self.channel).is_melodic()
                && self.notes.release(source, chan, event.id)
            {
                self.publish_note();
            }
            return;
        }
        // Let keys audition the loaded sound without recording or
        // editing the hidden grid. A pad never toggles an unseen step.
        if self.picker.is_some() && pad.is_some() {
            return;
        }
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "MIDI velocity is clamped to seven bits"
        )]
        let velocity = ((event.value.min(1.) * 127. + 0.5) as u8).max(1);
        if self.step_pads()
            && let Some(pad) = pad
        {
            self.patterns
                .press(self.channel, pad, pad, velocity, self.shift);
            self.edit_pattern();
            return;
        }
        let voice = if self.instrument(self.channel).is_melodic() {
            0
        } else if source == 1 {
            let Some(v) = pad.filter(|v| *v < 6) else {
                return;
            };
            usize::from(v)
        } else {
            let model = self.instrument(self.channel).model(self.channel);
            let Some(v) = crate::edit::drum_lane(model, event.id) else {
                return;
            };
            v
        };
        if seq && self.picker.is_none() && chan < 16 {
            let ch = self.channel;
            let note = Note {
                number: event.id,
                velocity,
            };
            if self.patterns.editing_notes() {
                self.patterns.note_key(ch, note, self.shift);
                self.edit_pattern();
                if self.shift {
                    return;
                }
            } else if self.patterns.recording {
                let clock = meters.record_step(
                    ch,
                    self.settings.transport,
                    self.patterns.slot(ch),
                    self.patterns.assignments()[ch],
                );
                if live && clock.is_none() {
                    // Still audition the strike while the new slot is queued.
                    self.patterns.end();
                    self.patterns.notice("WAIT FOR BAR");
                } else if self.instrument(ch).is_polyphonic() {
                    self.patterns.record_key(ch, note, clock);
                } else {
                    self.patterns
                        .enter(ch, note, voice, clock.map(|(step, _)| step));
                }
                self.edit_pattern();
            }
        }
        if self.instrument(self.channel).is_melodic() {
            let previous = self.notes.active();
            if self.notes.press(source, chan, event.id, velocity) {
                if previous.is_none() {
                    self.arp_sources = 0;
                }
                if source == 2 {
                    self.arp_sources |= 1_u16 << chan;
                }
                if previous.is_none_or(|(n, _)| n == event.id) {
                    self.attacks = self.attacks.wrapping_add(1);
                }
                self.publish_note();
            }
        } else {
            self.strike(voice, velocity);
        }
    }
    fn edit_pattern(&mut self) {
        self.edit_revision = self.edit_revision.wrapping_add(1);
    }
    fn bass_setting(&self, p: Parameter) -> Message {
        let value = self.automation[self.channel][p as usize];
        if value <= 127 {
            p.message(value)
        } else {
            self.settings.bass[self.channel].program.message(p)
        }
    }
    fn bass_turn(&mut self, p: Parameter, delta: i32) {
        if let Some(message) = touch::turn(self.bass_setting(p), delta) {
            self.settings.bass[self.channel].set_message(message);
            self.automation[self.channel][p as usize] = u8::MAX;
        }
    }
    fn drum_turn(&mut self, index: usize, delta: i32) {
        let d = &mut self.settings.kits[self.channel];
        let (v, max) = d.knob(index);
        if d.model == 3 && index == 3 {
            d.levels[d.voice] = moved(v, delta, max);
        } else {
            d.shape[index] = moved(v, delta, max);
        }
    }
    fn encoder(&mut self, id: u8, delta: i32) {
        let ch = self.channel;
        let d = i8::try_from(delta.clamp(-127, 127)).expect("encoder increment");
        if id == 5
            && self.picker.is_none()
            && let Page::Perform(bank) = self.page
        {
            self.navigate(Page::Perform(bank.turn(delta)));
            return;
        }
        if self.picker.is_none() && self.shift && id == 4 && self.page != Page::Help {
            self.open_picker(true);
        }
        if let Some(picker) = &mut self.picker {
            if matches!(id, 4 | 6) {
                picker.choice = picker.choice.browse(d);
            }
            return;
        }
        match id {
            4 => self.channel(usize::from(moved(
                u8::try_from(ch).expect("channel"),
                delta,
                3,
            ))),
            6 if self.page != Page::Help => {
                self.patterns.select(
                    ch,
                    moved(
                        self.patterns.slot(ch),
                        delta,
                        u8::try_from(wavegraph_patterns::SLOTS - 1).expect("slots"),
                    ),
                );
                self.edit_pattern();
            }
            5 if self.page == Page::Seq => {
                if self.shift && self.instrument(ch).is_melodic() {
                    self.patterns.transpose(ch, d);
                } else {
                    self.patterns.turn_b(ch, d);
                }
                self.edit_pattern();
            }
            5 if self.page == Page::Sound
                && self.shift
                && self.instrument(ch) == Instrument::Poly =>
            {
                self.turn_chord(d);
            }
            5 if self.page == Page::Sound && self.instrument(ch).is_synth() => {
                let page = self.synth_page[ch];
                let (value, max) = self.synth_patch(ch).selector(page);
                self.synth_select(moved(value, delta, max));
            }
            5 if self.page == Page::Sound && self.instrument(ch) == Instrument::Hoover => {
                let last = u8::try_from(wavegraph_hoover::Patch::PRESETS.len().saturating_sub(1))
                    .expect("Hoover presets");
                let preset = moved(self.hoover_preset[ch], delta, last);
                if preset != self.hoover_preset[ch] {
                    self.hoover_recall(preset);
                }
            }
            5 if self.page == Page::Sound && self.instrument(ch) == Instrument::Supersaw => {
                let next = moved(self.saw_preset[ch], delta, SawPatch::last_preset());
                if next != self.saw_preset[ch] {
                    self.saw_preset[ch] = next;
                    self.settings.supersaw[ch] = SawPatch::PRESETS[usize::from(next)].1;
                    self.drag = None;
                    self.fractions[..4].fill(0.);
                }
            }
            5 if self.page == Page::Sound && self.instrument(ch) == Instrument::Guitar => {
                let preset = moved(self.guitar_preset[ch], delta, last_preset());
                if preset != self.guitar_preset[ch] {
                    self.guitar_recall(preset);
                }
            }
            5 if self.page == Page::Sound && self.instrument(ch) == Instrument::Tb303 => {
                let bass = &mut self.settings.bass[ch];
                let preset = moved(
                    bass.preset,
                    delta,
                    u8::try_from(FactoryPreset::ALL.len() - 1).expect("303 presets"),
                );
                if preset != bass.preset {
                    bass.recall(preset);
                }
            }
            5 if self.page == Page::Sound => {
                let kit = &mut self.settings.kits[ch];
                if self.shift {
                    kit.levels[kit.voice] = moved(kit.levels[kit.voice], delta, 127);
                } else {
                    kit.voice =
                        usize::from(moved(u8::try_from(kit.voice).expect("kit voice"), delta, 5));
                }
            }
            0..=3 => {
                let i = usize::from(id);
                match self.page {
                    Page::Sound if self.instrument(ch).is_synth() => {
                        let page = self.synth_page[ch];
                        let patch = self.patch_mut(ch);
                        if let Some((value, max)) = patch.position(page, i) {
                            patch.set(page, i, moved(value, delta, max));
                        }
                    }
                    Page::Sound if self.instrument(ch) == Instrument::Hoover => {
                        let page = self.hoover_page[ch];
                        let patch = &mut self.settings.hoover[ch];
                        let (value, max) = page.position(*patch, i);
                        page.set(patch, i, moved(value, delta, max));
                    }
                    Page::Sound if self.instrument(ch) == Instrument::Supersaw => {
                        self.saw_turn(i, delta);
                    }
                    Page::Sound if self.instrument(ch) == Instrument::Guitar => {
                        self.guitar_page[ch].turn(&mut self.settings.guitar[ch], i, delta);
                    }
                    Page::Sound if self.instrument(ch) == Instrument::Tb303 => {
                        if let Some(p) = touch::parameter(self.row[ch], i) {
                            self.bass_turn(p, delta);
                        }
                    }
                    Page::Perform(bank) => {
                        if bank != Bank::Arp || self.instrument(ch).is_melodic() {
                            let value = &mut self.settings.performance.edit(ch, bank).values[i];
                            *value = moved(*value, delta, bank.limits()[i]);
                        }
                    }
                    Page::Contours => self.bass_turn(crate::panel::performance::CONTOUR[i], delta),
                    Page::Sound => self.drum_turn(i, delta),
                    Page::Mix => {
                        self.settings.levels[i] = moved(self.settings.levels[i], delta, 127)
                    }
                    Page::Seq => {
                        match i {
                            0 if self.shift => self.patterns.rotate(ch, d),
                            0 => self.patterns.turn_step(ch, d),
                            1 if self.shift && self.instrument(ch).is_melodic() => {
                                self.patterns.gate(ch, d)
                            }
                            1 => self.patterns.turn_bar(ch, d),
                            2 if self.shift => self.patterns.turn_length(ch, d),
                            2 => self.patterns.velocity(ch, d),
                            _ if self.shift => {
                                let amount =
                                    moved(self.patterns.shuffle.amount(), delta, Shuffle::MAX);
                                self.patterns.shuffle =
                                    Shuffle::new(amount).expect("clamped shuffle");
                            }
                            _ => {
                                let bpm = i32::from(self.settings.transport.bpm)
                                    .saturating_add(delta)
                                    .clamp(30, 300);
                                self.settings.transport.bpm = u16::try_from(bpm).expect("tempo");
                            }
                        }
                        self.edit_pattern();
                    }
                    Page::Help => {}
                }
            }
            _ => {}
        }
    }
    fn button(&mut self, id: u8, down: bool) {
        if id == 6 {
            self.shift = down;
            self.fractions[4..=5].fill(0.);
            if !down && self.picker.is_some_and(|p| p.held) {
                self.close_picker(true);
            }
            return;
        }
        if !down {
            return;
        }
        if self.picker.is_some() {
            match id {
                1 | 16 | 17 | 19 => self.close_picker(false),
                5 | 9 | 24 => self.close_picker(true),
                18 => self.encoder(4, -1),
                20 => self.encoder(4, 1),
                22 | 23 => self.run(id == 23),
                _ => {}
            }
            return;
        }
        if id == 19 && self.page != Page::Help {
            self.open_picker(false);
            return;
        }
        let ch = self.channel;
        if self.page == Page::Seq {
            match id {
                4 => self.patterns.tools(),
                5 | 15 if self.patterns.tools => self.patterns.tools(),
                5 | 15 if self.instrument(ch).is_polyphonic() => {
                    self.patterns.toggle_notes(ch);
                    self.fractions.fill(0.);
                }
                11 if self.instrument(ch).is_melodic() => self.patterns.tool(ch, Tool::Accent),
                12 if self.instrument(ch).is_melodic() => self.patterns.tool(ch, Tool::Slide),
                13 => self.patterns.tool(ch, Tool::Undo),
                18 => self.patterns.turn_step(ch, -1),
                20 => self.patterns.turn_step(ch, 1),
                21 if self.shift => {
                    self.patterns.notice(if self.settings.transport.playing() {
                        "STOP TO SAVE"
                    } else {
                        self.save_requested = true;
                        "SAVING"
                    });
                }
                21 => self.patterns.toggle_record(),
                9 | 24 => self.patterns.press_data(ch, self.shift),
                _ => return self.common_button(id),
            }
            self.edit_pattern();
            return;
        }
        self.common_button(id);
    }

    fn common_button(&mut self, id: u8) {
        let ch = self.channel;
        if id == 4
            && let Page::Perform(bank) = self.page
        {
            if bank != Bank::Arp || self.instrument(ch).is_melodic() {
                self.settings.performance.edit(ch, bank).on ^= true;
                self.drag = None;
            }
            return;
        }
        match id {
            0 => {
                let selected = self.instrument(ch).is_melodic().then_some(BASS_TRACKS[ch]);
                let route = &mut self.settings.note_route;
                route.bind(if selected == route.source() {
                    None
                } else {
                    selected
                });
            }
            1 | 10 | 16 => self.navigate(Page::Sound),
            11 if self.page != Page::Seq => self.envelopes(),
            12 if self.page != Page::Seq => {
                if self.page == Page::Perform(Bank::Arp) && self.instrument(ch).is_melodic() {
                    self.settings.performance.latch[ch] ^= true;
                } else {
                    self.navigate(Page::Perform(Bank::Arp));
                }
            }
            13 if self.page != Page::Seq => self.navigate(Page::Perform(Bank::Send)),
            4 if self.page == Page::Mix => self.navigate(Page::Perform(Bank::Send)),
            4 if self.page == Page::Contours => self.navigate(Page::Sound),
            2 if self.settings.performance.solo.is_some() => self.settings.performance.solo = None,
            2 | 14 => self.navigate(Page::Mix),
            3 => self.settings.muted[ch] = !self.settings.muted[ch],
            4 if self.instrument(ch) == Instrument::Hoover => {
                self.hoover_page[ch] = self.hoover_page[ch].next();
                self.navigate(Page::Sound);
            }
            4 if self.instrument(ch) == Instrument::Supersaw => {
                self.saw_page[ch] = self.saw_page[ch].next();
                self.navigate(Page::Sound);
            }
            4 if self.instrument(ch) == Instrument::Guitar => {
                self.guitar_page[ch] = self.guitar_page[ch].next();
                self.navigate(Page::Sound);
            }
            4 if self.instrument(ch).is_synth() => {
                self.synth_page[ch] = self.synth_page[ch].next();
                self.navigate(Page::Sound);
            }
            4 if self.instrument(ch) == Instrument::Tb303 => {
                self.row[ch] = (self.row[ch] + 1) % 3;
                self.navigate(Page::Sound);
            }
            4 => self.strike(self.settings.kits[ch].voice, 112),
            5 | 15 => self.navigate(Page::Seq),
            17 => {
                if self.page == Page::Help {
                    self.navigate(self.before_help);
                } else {
                    self.before_help = self.page;
                    self.navigate(Page::Help);
                }
            }
            22 => self.run(false),
            23 => self.run(true),
            _ => {}
        }
    }
    fn envelopes(&mut self) {
        let ch = self.channel;
        let flip = |page| {
            if page == SynthPage::Amp {
                SynthPage::Filter
            } else {
                SynthPage::Amp
            }
        };
        match self.instrument(ch) {
            Instrument::Tb303 if self.page != Page::Contours => {
                self.navigate(Page::Contours);
                return;
            }
            Instrument::Mono | Instrument::Poly => self.synth_page[ch] = flip(self.synth_page[ch]),
            Instrument::Supersaw => self.saw_page[ch] = flip(self.saw_page[ch]),
            Instrument::Hoover => {
                self.hoover_page[ch] = if self.hoover_page[ch] == HooverPage::ALL[1] {
                    HooverPage::ALL[2]
                } else {
                    HooverPage::ALL[1]
                };
            }
            Instrument::Guitar => self.guitar_page[ch] = GuitarPage::Bend,
            Instrument::Tb303 | Instrument::Tr808 | Instrument::Tr909 => {}
        }
        self.navigate(Page::Sound);
    }

    fn performance_touch(&mut self, bank: Bank, x: i32, y: i32) {
        use crate::panel::performance::{Hit, hit};
        let ch = self.channel;
        let available = bank != Bank::Arp || self.instrument(ch).is_melodic();
        match hit(x, y) {
            Some(Hit::Tab(next)) => self.navigate(Page::Perform(next)),
            Some(Hit::Bypass) => self.common_button(4),
            Some(Hit::Hold) if available && bank == Bank::Arp => {
                self.settings.performance.latch[ch] ^= true;
            }
            Some(Hit::Hold) if !bank.global() && self.instrument(ch) == Instrument::Guitar => {
                self.settings.performance.guitar_comp[ch] ^= true;
            }
            Some(Hit::Solo) => {
                let solo = &mut self.settings.performance.solo;
                *solo = (*solo != Some(ch)).then_some(ch);
            }
            Some(Hit::Reset) if available => self.settings.performance.restore(ch, bank),
            Some(Hit::Fader(i)) if available && bank.limits()[i] != 0 => {
                self.drag = Some(Drag::Perform(i));
                self.settings.performance.edit(ch, bank).values[i] =
                    synth::fader_at(y, bank.limits()[i]);
            }
            _ => {}
        }
    }

    fn contour_drag(&mut self, i: usize, y: i32) {
        let p = crate::panel::performance::CONTOUR[i];
        self.settings.bass[self.channel].set(p, synth::fader_at(y, 127));
        self.automation[self.channel][p as usize] = u8::MAX;
    }

    fn guitar_recall(&mut self, preset: u8) {
        let ch = self.channel;
        self.guitar_preset[ch] = preset;
        self.settings.guitar[ch] = wavegraph_guitar::PRESETS[usize::from(preset)].params;
        self.drag = None;
        self.fractions[..4].fill(0.);
    }

    fn hoover_recall(&mut self, preset: u8) {
        let ch = self.channel;
        self.hoover_preset[ch] = preset;
        self.settings.hoover[ch] = wavegraph_hoover::Patch::PRESETS[usize::from(preset)].1;
        self.drag = None;
        self.fractions[..4].fill(0.);
    }

    fn saw_turn(&mut self, i: usize, delta: i32) {
        let page = self.saw_page[self.channel];
        let patch = &mut self.settings.supersaw[self.channel];
        let (value, max) = patch.position(page, i);
        patch.set(page, i, moved(value, delta, max));
    }

    fn saw_drag(&mut self, i: usize, y: i32, dy: i32) {
        let page = self.saw_page[self.channel];
        if page == SynthPage::Tone && i >= 2 {
            // Relative knob drags pick up at the saved value.
            self.saw_turn(i, dy);
        } else {
            let patch = &mut self.settings.supersaw[self.channel];
            let (_, max) = patch.position(page, i);
            patch.set(page, i, synth::fader_at(y, max));
        }
    }

    fn hoover_fader(&mut self, i: usize, y: i32) {
        let ch = self.channel;
        let page = self.hoover_page[ch];
        let patch = &mut self.settings.hoover[ch];
        let (_, max) = page.position(*patch, i);
        page.set(patch, i, hoover::fader_at(y, max));
        self.drag = Some(Drag::Hoover(i));
    }

    fn turn_chord(&mut self, delta: i8) {
        let chord = &mut self.settings.chord[self.channel];
        *chord = chord.turn(delta);
    }
    fn synth_select(&mut self, index: u8) {
        let ch = self.channel;
        let page = self.synth_page[ch];
        if index != self.synth_patch(ch).selector(page).0 {
            // A new source must not redirect an in-flight finger or a
            // fractional detent to the other envelope.
            self.drag = None;
            self.fractions[..4].fill(0.);
            self.patch_mut(ch).select(page, index);
        }
    }
    fn synth_fader(&mut self, i: usize, y: i32) {
        let ch = self.channel;
        let page = self.synth_page[ch];
        let patch = self.patch_mut(ch);
        if let Some((_, max)) = patch.position(page, i) {
            patch.set(page, i, synth::fader_at(y, max));
            self.drag = Some(Drag::Synth(i));
        }
    }
    fn touch(&mut self, id: u8, x: i32, y: i32) {
        let ch = self.channel;
        if self.picker.is_some() {
            if id == 0 {
                if y >= 282 {
                    self.button(u8::try_from(x / 80).expect("softkey"), true);
                } else if let Some(choice) = crate::panel::picker_hit(x, y) {
                    self.close_picker(false);
                    self.assign(ch, choice);
                } else if crate::panel::header_hit(x, y).is_some() {
                    self.close_picker(false);
                }
            }
            return;
        }
        let pointer_y = f32::from(i16::try_from(y).expect("screen height"));
        if id == 2 {
            if self.page == Page::Seq {
                self.patterns.release(ch, u8::MAX);
                self.edit_pattern();
            }
            self.drag = None;
            return;
        }
        if id == 1 {
            let dy = self.last_y - y;
            self.last_y = y;
            if self.page == Page::Seq && self.patterns.drag(ch, dy) {
                self.edit_pattern();
                return;
            }
            match self.drag {
                Some(Drag::Dial(ref mut capture)) => {
                    if let Some(edit) = capture.move_to(pointer_y, self.shift)
                        && let dial::Gesture::Change(message) = edit.gesture
                    {
                        self.settings.bass[edit.target.entity].set_message(message);
                        self.automation[edit.target.entity][edit.target.parameter as usize] =
                            u8::MAX;
                    }
                }
                Some(Drag::Perform(i)) => {
                    if let Page::Perform(bank) = self.page {
                        self.settings.performance.edit(ch, bank).values[i] =
                            synth::fader_at(y, bank.limits()[i]);
                    }
                }
                Some(Drag::Contour(i)) => self.contour_drag(i, y),
                Some(Drag::Bass(p)) => self.bass_turn(p, dy),
                Some(Drag::Synth(i)) => self.synth_fader(i, y),
                Some(Drag::Saw(i)) => self.saw_drag(i, y, dy),
                Some(Drag::Hoover(i)) => self.hoover_fader(i, y),
                Some(Drag::Guitar(ref mut capture)) => {
                    capture.move_to(pointer_y, self.shift, &mut self.settings.guitar);
                }
                Some(Drag::Drum(i)) => self.drum_turn(i, dy),
                Some(Drag::Fader(i)) => self.settings.levels[i] = mixer::fader_level(y),
                Some(Drag::Gain(i)) => self.settings.kits[ch].levels[i] = drums::gain_at(i, x),
                None => {}
            }
            return;
        }
        if id != 0 {
            return;
        }
        self.drag = None;
        self.last_y = y;
        if let Some(channel) = crate::panel::header_hit(x, y) {
            if channel == ch && self.page != Page::Help {
                self.open_picker(false);
            } else {
                self.channel(channel);
            }
            return;
        }
        if y >= 282 {
            self.button(u8::try_from(x / 80).expect("softkey"), true);
            return;
        }
        match self.page {
            Page::Perform(bank) => self.performance_touch(bank, x, y),
            Page::Contours => {
                if (32..171).contains(&y) {
                    self.navigate(Page::Sound);
                } else if let Some(i) = crate::panel::performance::fader_hit(x, y) {
                    self.contour_drag(i, y);
                    self.drag = Some(Drag::Contour(i));
                }
            }
            Page::Mix => match mixer::hit(x, y) {
                Some(mixer::Action::Select(i)) => self.channel(i),
                Some(mixer::Action::Level(i, v)) => {
                    self.settings.levels[i] = v;
                    self.drag = Some(Drag::Fader(i));
                }
                Some(mixer::Action::Mute(i)) => self.settings.muted[i] = !self.settings.muted[i],
                None => {}
            },
            Page::Sound if self.instrument(ch) == Instrument::Supersaw => {
                match supersaw::hit(x, y, self.saw_page[ch]) {
                    Some(supersaw::Hit::Page(page)) => {
                        self.saw_page[ch] = page;
                        self.navigate(Page::Sound);
                    }
                    Some(supersaw::Hit::Control(i)) => {
                        self.saw_drag(i, y, 0);
                        self.drag = Some(Drag::Saw(i));
                    }
                    None => {}
                }
            }
            Page::Sound if self.instrument(ch) == Instrument::Guitar => match guitar::hit(x, y) {
                Some(guitar::Hit::Preset) => {
                    self.fractions[5] = 0.;
                    self.guitar_recall(if self.guitar_preset[ch] == last_preset() {
                        0
                    } else {
                        self.guitar_preset[ch] + 1
                    });
                }
                Some(guitar::Hit::Page(page)) => {
                    self.guitar_page[ch] = page;
                    self.navigate(Page::Sound);
                }
                Some(guitar::Hit::Knob(i)) => {
                    self.drag = self.guitar_page[ch]
                        .capture(ch, self.settings.guitar[ch], i, pointer_y)
                        .map(Drag::Guitar);
                }
                None => {}
            },
            Page::Sound if self.instrument(ch) == Instrument::Hoover => match hoover::hit(x, y) {
                Some(hoover::Hit::Preset(i)) => {
                    self.fractions[5] = 0.;
                    self.hoover_recall(i);
                }
                Some(hoover::Hit::Page(page)) => {
                    self.hoover_page[ch] = page;
                    self.navigate(Page::Sound);
                }
                Some(hoover::Hit::Fader(i)) => self.hoover_fader(i, y),
                None => {}
            },
            Page::Sound if self.instrument(ch).is_synth() => {
                match synth::hit(
                    x,
                    y,
                    self.synth_page[ch],
                    self.instrument(ch) == Instrument::Poly,
                ) {
                    Some(synth::Hit::Chord) => {
                        self.fractions[5] = 0.;
                        self.turn_chord(1);
                    }
                    Some(synth::Hit::Page(page)) => {
                        self.synth_page[ch] = page;
                        self.navigate(Page::Sound);
                    }
                    Some(synth::Hit::Select(index)) => {
                        self.fractions[5] = 0.;
                        self.synth_select(index);
                    }
                    Some(synth::Hit::Fader(i)) => self.synth_fader(i, y),
                    None => {}
                }
            }
            Page::Sound if self.instrument(ch) == Instrument::Tb303 => {
                if (249..467).contains(&x) && (179..269).contains(&y) {
                    self.navigate(Page::Contours);
                    return;
                }
                if let Some(p) = touch::hit(x, y) {
                    self.row[ch] = touch::bank(p);
                    if let Some((p, v)) = touch::switch_value(x, y) {
                        self.settings.bass[ch].set(p, v);
                        self.automation[ch][p as usize] = u8::MAX;
                    } else if !matches!(p, Parameter::Waveform | Parameter::Muffler) {
                        self.drag = Some(
                            dial::Drag::capture(ch, self.bass_setting(p), pointer_y)
                                .map_or(Drag::Bass(p), |(capture, _)| Drag::Dial(capture)),
                        );
                    }
                }
            }
            Page::Sound => match drums::touch(x, y) {
                Some(drums::Touch::Pad(v)) => {
                    self.settings.kits[ch].voice = v;
                    self.strike(v, 112);
                }
                Some(drums::Touch::Gain { voice, value }) => {
                    let kit = &mut self.settings.kits[ch];
                    kit.voice = voice;
                    kit.levels[voice] = value;
                    self.drag = Some(Drag::Gain(voice));
                }
                Some(drums::Touch::Shape(i)) => self.drag = Some(Drag::Drum(i)),
                None => {}
            },
            Page::Seq => {
                if let Some(hit) = self.patterns.hit(ch, x, y) {
                    if hit == Hit::Record && self.shift {
                        self.button(21, true);
                    } else {
                        self.patterns.touch(ch, hit, self.shift);
                        self.edit_pattern();
                    }
                }
            }
            Page::Help => {}
        }
    }
    #[cfg(test)]
    pub(crate) fn event(&mut self, event: &Event) {
        self.event_at(event, &Meters::new());
    }
    pub(crate) fn sdk_event(
        &mut self,
        host: &mut impl vibefm::ControlHost,
        event: &Event,
        meters: &Meters,
    ) {
        // A Link start can wait for the next bar, and a DAW can ignore
        // either request. Only a host transport event confirms the change.
        if let vibefm::Event::Button { button, down: true } = (*event).into()
            && matches!(button, vibefm::Button::PLAY | vibefm::Button::STOP)
        {
            let play = button == vibefm::Button::PLAY;
            if host.request_play(play) {
                if !play {
                    self.settings.performance.release(self.channel);
                    self.notes.clear();
                    self.publish_note();
                }
                return;
            }
        }
        let before = self.settings.transport.bpm;
        self.event_at(event, meters);
        let bpm = self.settings.transport.bpm;
        if event.kind == ENCODER && before != bpm {
            host.request_tempo(f32::from(bpm));
        }
    }

    pub(crate) fn event_at(&mut self, event: &Event, meters: &Meters) {
        match event.kind {
            SAVE => self.save_requested = true,
            NOTE => self.note(event, meters),
            // The SDK transfers SHIFT to its softkey browser with a
            // synthetic release. Do not commit an instrument on that edge.
            BUTTON if event.id == 6 && event.down == 0 && event.value < 0. => {
                self.shift = false;
                self.fractions[4..=5].fill(0.);
                if let Some(picker) = &mut self.picker {
                    picker.held = false;
                }
            }
            BUTTON => self.button(event.id, event.down != 0),
            ENCODER if event.value.is_finite() => {
                if let Some(f) = self.fractions.get_mut(usize::from(event.id)) {
                    *f = (*f + event.value).clamp(-1024., 1024.);
                    #[allow(
                        clippy::cast_possible_truncation,
                        reason = "Accumulate fractional detents until a whole detent has arrived"
                    )]
                    let delta = *f as i16;
                    *f -= f32::from(delta);
                    if delta != 0 {
                        self.encoder(event.id, i32::from(delta));
                    }
                }
            }
            TOUCH if (0.0..163840.).contains(&event.value) => {
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "SDK encodes integral screen coordinates in its float field"
                )]
                let pos = event.value as i32;
                if pos % 512 < 480 {
                    self.touch(event.id, pos % 512, pos / 512);
                }
            }
            TRANSPORT if event.id == 0 => self.run(event.down != 0),
            TRANSPORT if event.id == 1 && event.value.is_finite() && event.value > 0. => {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "Tempo is clamped to the sequencer's range"
                )]
                {
                    self.settings.transport.bpm = (event.value + 0.5).clamp(30., 300.) as u16;
                }
            }
            MIDI if event.midi[0] & 0xf0 == 0xb0 && matches!(event.midi[1], 120 | 123) => {
                let channel = event.midi[0] & 15;
                if self.notes.release_channel(2, channel) {
                    self.publish_note();
                } else if self.notes.active().is_some()
                    || !self.settings.performance.latch[self.channel]
                    || self.arp_sources & (1_u16 << channel) == 0
                {
                    return;
                }
                if self.notes.active().is_none() {
                    self.arp_sources = 0;
                    self.settings.performance.release(self.channel);
                }
                if event.midi[1] == 120 && self.notes.active().is_none() {
                    self.settings.notes[self.channel].silence = true;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
