//! Map the SDK's buttons, relative encoders, MIDI, and touch to the rack.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Input is bounded to four channels, their control banks, and native 480 by 320 coordinates"
)]
use crate::{
    held::HeldNotes,
    link::{Meters, Settings},
    output::BASS_TRACKS,
    panel::{drums, mixer},
    sequence::{
        PatternPage,
        page::{Hit, Tool},
    },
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
    Seq,
    Help,
}

#[derive(Clone, Copy)]
enum Drag {
    Dial(dial::Drag<usize>),
    Bass(Parameter),
    Drum(usize),
    Gain(usize),
    Fader(usize),
}

#[repr(C)]
pub(crate) struct Event {
    pub(crate) kind: u8,
    pub(crate) id: u8,
    pub(crate) down: u8,
    pub(crate) midi: [u8; 3],
    pub(crate) value: f32,
}
const _: () = assert!(size_of::<Event>() == 12 && core::mem::offset_of!(Event, value) == 8);
const NOTE: u8 = 9;
const BUTTON: u8 = 3;
const ENCODER: u8 = 4;
const MIDI: u8 = 5;
const TRANSPORT: u8 = 8;
const TOUCH: u8 = 16;
const SAVE: u8 = 18;
pub(crate) struct Controls {
    pub(crate) settings: Settings,
    pub(crate) automation: [[u8; Parameter::ALL.len()]; 2],
    pub(crate) patterns: PatternPage,
    pub(crate) page: Page,
    pub(crate) channel: usize,
    pub(crate) row: [u8; 2],
    pub(crate) overlay: u8,
    pub(crate) edit_revision: u32,
    notes: HeldNotes,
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
    pub(crate) fn take_save_request(&mut self) -> bool {
        core::mem::take(&mut self.save_requested)
    }

    pub(crate) fn fifth_label(&self) -> &'static core::ffi::CStr {
        if self.page == Page::Seq {
            if self.patterns.tools {
                c"STEPS"
            } else {
                c"TOOLS"
            }
        } else if self.channel < 2 {
            c"ROW"
        } else {
            c"HIT"
        }
    }
    pub(crate) fn new() -> Self {
        Self {
            settings: Settings::new(),
            automation: [[u8::MAX; Parameter::ALL.len()]; 2],
            patterns: PatternPage::default(),
            page: Page::Sound,
            channel: 0,
            row: [0; 2],
            overlay: 0,
            edit_revision: 0,
            notes: HeldNotes::new(),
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
        if self.page != Page::Seq {
            return (0, 0.);
        }
        let ch = self.channel;
        if !self.step_pads() {
            return if ch < 2 || pad < 6 {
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
        if self.channel < 2 {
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
            self.patterns.end();
            self.patterns.tools = false;
            self.patterns.recording = false;
        }
        self.page = page;
        self.fractions.fill(0.);
        self.drag = None;
    }
    fn channel(&mut self, ch: usize) {
        if ch != self.channel && ch < 4 {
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
        let hit = &mut self.settings.hits[self.channel - 2][voice];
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
            if self.channel < 2 && self.notes.release(source, chan, event.id) {
                self.publish_note();
            }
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
        let voice = if self.channel < 2 {
            0
        } else if source == 1 {
            let Some(v) = pad.filter(|v| *v < 6) else {
                return;
            };
            usize::from(v)
        } else {
            let Some(v) = crate::edit::drum_lane(self.channel, event.id) else {
                return;
            };
            v
        };
        if seq && self.patterns.recording && chan < 16 {
            let ch = self.channel;
            let step = meters.record_step(ch, self.settings.transport, self.patterns.slot(ch));
            if !live || step.is_some() {
                self.patterns.enter(
                    ch,
                    Note {
                        number: event.id,
                        velocity,
                    },
                    voice,
                    step,
                );
            } else {
                // Still audition the strike while the new slot is queued.
                self.patterns.notice("WAIT FOR BAR");
            }
            self.edit_pattern();
        }
        if self.channel < 2 {
            let previous = self.notes.active();
            if self.notes.press(source, chan, event.id, velocity) {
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
        let d = &mut self.settings.kits[self.channel - 2];
        let (v, max) = d.knob(index);
        if self.channel == 3 && index == 3 {
            d.levels[d.voice] = moved(v, delta, max);
        } else {
            d.shape[index] = moved(v, delta, max);
        }
    }
    fn encoder(&mut self, id: u8, delta: i32) {
        let ch = self.channel;
        let d = i8::try_from(delta.clamp(-127, 127)).expect("encoder increment");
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
                if self.shift && ch < 2 {
                    self.patterns.transpose(ch, d);
                } else {
                    self.patterns.turn_b(ch, d);
                }
                self.edit_pattern();
            }
            5 if self.page == Page::Sound && ch < 2 => {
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
                let kit = &mut self.settings.kits[ch - 2];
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
                    Page::Sound if ch < 2 => {
                        if let Some(p) = touch::parameter(self.row[ch], i) {
                            self.bass_turn(p, delta);
                        }
                    }
                    Page::Sound => self.drum_turn(i, delta),
                    Page::Mix => {
                        self.settings.levels[i] = moved(self.settings.levels[i], delta, 127)
                    }
                    Page::Seq => {
                        match i {
                            0 if self.shift => self.patterns.rotate(ch, d),
                            0 => self.patterns.turn_step(ch, d),
                            1 if self.shift && ch < 2 => self.patterns.gate(ch, d),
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
            return;
        }
        if !down {
            return;
        }
        let ch = self.channel;
        if self.page == Page::Seq {
            match id {
                4 => self.patterns.tools(),
                5 | 15 if self.patterns.tools => self.patterns.tools(),
                11 if ch < 2 => self.patterns.tool(ch, Tool::Accent),
                12 if ch < 2 => self.patterns.tool(ch, Tool::Slide),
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
        match id {
            0 => {
                let route = &mut self.settings.note_route;
                let selected = BASS_TRACKS.get(ch).copied();
                route.bind(if selected == route.source() {
                    None
                } else {
                    selected
                });
            }
            1 | 10 | 16 => self.navigate(Page::Sound),
            2 | 14 => self.navigate(Page::Mix),
            3 => self.settings.muted[ch] = !self.settings.muted[ch],
            4 if ch < 2 => {
                self.row[ch] = (self.row[ch] + 1) % 3;
                self.navigate(Page::Sound);
            }
            4 => self.strike(self.settings.kits[ch - 2].voice, 112),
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
    fn touch(&mut self, id: u8, x: i32, y: i32) {
        let ch = self.channel;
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
                Some(Drag::Bass(p)) => self.bass_turn(p, dy),
                Some(Drag::Drum(i)) => self.drum_turn(i, dy),
                Some(Drag::Fader(i)) => self.settings.levels[i] = mixer::fader_level(y),
                Some(Drag::Gain(i)) => self.settings.kits[ch - 2].levels[i] = drums::gain_at(i, x),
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
            self.channel(channel);
            return;
        }
        if y >= 282 {
            self.button(u8::try_from(x / 80).expect("softkey"), true);
            return;
        }
        match self.page {
            Page::Mix => match mixer::hit(x, y) {
                Some(mixer::Action::Select(i)) => self.channel(i),
                Some(mixer::Action::Level(i, v)) => {
                    self.settings.levels[i] = v;
                    self.drag = Some(Drag::Fader(i));
                }
                Some(mixer::Action::Mute(i)) => self.settings.muted[i] = !self.settings.muted[i],
                None => {}
            },
            Page::Sound if ch < 2 => {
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
                    self.settings.kits[ch - 2].voice = v;
                    self.strike(v, 112);
                }
                Some(drums::Touch::Gain { voice, value }) => {
                    let kit = &mut self.settings.kits[ch - 2];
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
    pub(crate) fn event_at(&mut self, event: &Event, meters: &Meters) {
        match event.kind {
            SAVE => self.save_requested = true,
            NOTE => self.note(event, meters),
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
            MIDI if event.midi[0] & 0xf0 == 0xb0
                && matches!(event.midi[1], 120 | 123)
                && self.notes.release_channel(2, event.midi[0] & 15) =>
            {
                self.publish_note();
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
