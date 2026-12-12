//! WG-338 rack controls in logical panel coordinates.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Each rack row shows sixteen steps at a time. Layout indices and integral logical pixels fit exactly in f32; MIDI values and pointer-derived indices are range checked before narrowing."
)]
mod banks;
mod bass;
mod devices;
mod draw;
mod files;
mod layout;
mod number;
mod presentation;
mod presets;
pub(crate) mod project;
pub(crate) use devices::Area;
pub(crate) use files::{FileAction, FileRequest, FileWork, Leave};
mod retained;
mod song;
mod sync_controls;

use bass::{BassAction, BassEdit, is_black};
#[cfg(test)]
pub(crate) use layout::FULL_RACK_HEIGHT;
pub(crate) use layout::RackLayout;
use layout::{DividerDrag, RackSizing};
pub(crate) use presentation::RackView;
pub(crate) use retained::{Control, ControlValues, FaceState, PerformanceState};

use crate::patterns::{TRACKS, lane_pitch};
use wavegraph::catalog::instrument;
use wavegraph::{Editor, InstrumentId, MidiCommand, Note, Pattern, TrackBinding};
use wavegraph_303::{
    Performance, Program, Tb303,
    ui::{dial, rack},
};
use wavegraph_808::{Tr808, Voice as Drum808};
use wavegraph_909::{
    Controls as Controls909, Parameter as Parameter909, Tr909, Voice as Drum909, ui as drum_dial,
};
use wavegraph_sequencer::drum::DrumEdit;
use wavegraph_ui::{
    ColorScheme, Colorable,
    gesture::{DialMotion, Gesture},
};
use winit::keyboard::{KeyCode, ModifiersState};

pub(crate) const WIDTH: f32 = 1264.0;
/// Design width with a 110-unit channel mixer and the outer gutter.
pub(crate) const RACK_WIDTH: f32 = WIDTH + 110. + layout::GAP as f32;
pub(crate) const HEIGHT: f32 = 876. + 4. * layout::FX_HEIGHT as f32;
const GRID_X: f32 = 376.0;
const STEPS: usize = 16;

pub(crate) enum Wordmark {
    Rack,
    BassLine,
}

pub(crate) trait Canvas {
    fn painter(
        &mut self,
    ) -> impl wavegraph_ui::PathPainter<Color = u32, Error = core::convert::Infallible>;
    /// Compose a faceplate's uniform fit with the rack transform, or return to rack coordinates.
    fn set_face(&mut self, fit: Option<wavegraph_ui::layout::PanelTransform>);
    /// Place the outlined lettering at its top-left corner.
    fn wordmark(&mut self, x: f32, y: f32, mark: Wordmark);
    /// Colors are opaque 0xRRGGBB. Text is positioned by its top-left corner.
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: u32);
    fn monitor_glass(&mut self, b: Bounds, color: u32) {
        self.rect(b.x - 1., b.y - 1., b.width + 2., b.height + 2., 0x131514);
        self.rect(b.x, b.y, b.width, b.height, color);
    }
    fn line(&mut self, x: f32, y: f32, x2: f32, y2: f32, width: f32, color: u32);
    fn text(&mut self, x: f32, y: f32, size: f32, s: &str, color: u32);
    fn centered_text(&mut self, center_x: f32, y: f32, size: f32, s: &str, color: u32);
    fn circle(&mut self, x: f32, y: f32, r: f32, color: u32);
    fn rounded_rect(&mut self, bounds: Bounds, radius: f32, color: u32);
    fn rounded_gradient(&mut self, bounds: Bounds, left: f32, right: f32, colors: [u32; 3]);
    fn triangle(&mut self, a: (f32, f32), b: (f32, f32), c: (f32, f32), color: u32);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bounds {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

impl Bounds {
    pub(crate) const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
    fn centered_y(self, height: f32) -> f32 {
        self.y + (self.height - height) * 0.5
    }
}

pub(crate) const DECK: Bounds = Bounds::new(415., 3., 129., 55.);
const POSITION: Bounds = Bounds::new(DECK.x + DECK.width + 7., 3., 111., 55.);
const PLAY: Bounds = Bounds::new(DECK.x, 22., 73., 36.);
const RECORD: Bounds = Bounds::new(
    PLAY.x + PLAY.width,
    PLAY.y,
    DECK.width - PLAY.width,
    PLAY.height,
);
const SOURCE_SWITCH: Bounds = Bounds::new(DECK.x + 55., DECK.y, 26., PLAY.y - DECK.y);
const STEP_BUTTON_Y: f32 = 6.5;
const MINUS: Bounds = Bounds::new(370.0, STEP_BUTTON_Y, 34.0, 27.0);
const PLUS: Bounds = Bounds::new(409.0, STEP_BUTTON_Y, 34.0, 27.0);
const HIT: Bounds = Bounds::new(453.0, STEP_BUTTON_Y, 74.0, 27.0);
const ACCENT: Bounds = Bounds::new(535.0, STEP_BUTTON_Y, 80.0, 27.0);
const SLIDE: Bounds = Bounds::new(623.0, STEP_BUTTON_Y, 70.0, 27.0);

const TITLES: [&str; 4] = ["TB-303 A", "TB-303 B", "TR-808", "TR-909"];
pub(crate) const INSTRUMENT_COLORS: [ColorScheme; 4] = [
    Tb303::COLOR_SCHEME,
    Tb303::COLOR_SCHEME,
    Tr808::COLOR_SCHEME,
    Tr909::COLOR_SCHEME,
];
const DRUM808: &[(u8, &str)] = &Drum808::LANES;
const DRUM909: &[(u8, &str)] = &Drum909::LANES;

fn lanes(track: usize) -> &'static [(u8, &'static str)] {
    match track {
        2 => DRUM808,
        3 => DRUM909,
        _ => &[],
    }
}

#[derive(Clone, Copy)]
struct Knob {
    name: &'static str,
    cc: u8,
    /// Position on the drawn dial, including edits between MIDI steps.
    position: f32,
}

impl Knob {
    fn drum909(parameter: Parameter909, controls: Controls909) -> Self {
        Self {
            name: parameter.label(),
            cc: parameter.cc(),
            position: controls.setting(parameter).position(),
        }
    }

    fn drum808(control: instrument::Control, sound: &instrument::Snapshot) -> Self {
        Self {
            name: control.label,
            cc: u8::try_from(control.id).expect("808 MIDI controller"),
            position: (control.position)(sound.value(control.id).expect("808 timbre dial")),
        }
    }

    fn midi_value(self) -> u8 {
        self.position.round() as u8
    }
}

fn midi(unit: f32) -> u8 {
    (127. * unit.clamp(0., 1.)).round() as u8
}

struct Track {
    binding: TrackBinding,
    /// Index into the editor's collection of sequenced instruments.
    pattern: usize,
    knobs: Vec<Knob>,
    square: bool,
    muffler: u8,
}

impl Track {
    fn show_bass(&mut self, program: Program) {
        self.square = program.waveform == wavegraph_303::Waveform::Square;
        self.muffler = program.muffler as u8;
        self.knobs.clear();
        self.knobs.extend(rack::DIALS.map(|(name, parameter)| {
            Knob {
                name,
                cc: parameter.cc(),
                position: dial::position(program.message(parameter))
                    .unwrap_or_else(|| f32::from(program.midi_value(parameter))),
            }
        }));
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
struct Selection {
    track: usize,
    lane: usize,
    step: usize,
}

#[derive(Clone, Copy)]
enum PaintMode {
    Write(Note),
    Clear,
    Drum(DrumEdit),
    Accent(bool),
    Slide(bool),
}

type Instance = InstrumentId<&'static str>;
type DrumTarget = wavegraph_core::parameter::ParameterRef<Instance, u16>;

pub(crate) enum DialEdit {
    Bass(dial::Edit<Instance>),
    Drum808(wavegraph_ui::gesture::Edit<DrumTarget, f32>),
    Drum909(drum_dial::Edit<Instance>),
}

#[derive(Clone, Copy)]
enum DialCapture {
    Bass(dial::Drag<Instance>),
    Drum808(wavegraph_ui::gesture::DialDrag<DrumTarget, f32>),
    Drum909(drum_dial::Drag<Instance>),
}

impl DialCapture {
    fn move_to(&mut self, y: f32, fine: bool) -> Option<DialEdit> {
        match self {
            Self::Bass(drag) => drag.move_to(y, fine).map(DialEdit::Bass),
            Self::Drum808(drag) => drag.move_to(y, fine).map(DialEdit::Drum808),
            Self::Drum909(drag) => drag.move_to(y, fine).map(DialEdit::Drum909),
        }
    }

    fn end(self) -> DialEdit {
        match self {
            Self::Bass(drag) => DialEdit::Bass(drag.end()),
            Self::Drum808(drag) => DialEdit::Drum808(drag.end()),
            Self::Drum909(drag) => DialEdit::Drum909(drag.end()),
        }
    }

    fn cancel(self) -> DialEdit {
        match self {
            Self::Bass(drag) => DialEdit::Bass(drag.cancel()),
            Self::Drum808(drag) => DialEdit::Drum808(drag.cancel()),
            Self::Drum909(drag) => DialEdit::Drum909(drag.cancel()),
        }
    }
}

#[derive(Clone, Copy)]
enum Drag {
    Dial {
        row: usize,
        drag: DialCapture,
    },
    Divider(DividerDrag),
    Grid(Selection, PaintMode),
    BassStep(usize, Option<bool>),
    Pitch(usize),
    Knob {
        track: usize,
        knob: usize,
        motion: DialMotion,
        sent: u8,
    },
    DrumGain {
        track: usize,
        lane: usize,
    },
    Fader(devices::Group, Bounds, i16),
    Device {
        group: devices::Group,
        index: usize,
        y: f32,
        value: f32,
        range: i16,
        min: i16,
    },
}

pub(crate) struct Panel {
    sources: alloc::sync::Arc<Vec<wavegraph::TrackBank>>,
    files: files::Files,
    page: RackLayout,
    layout: RackLayout,
    artwork: RackLayout,
    sizing: RackSizing,
    view: RackView,
    window_size: (f32, f32),
    sync: sync_controls::SyncControls,
    devices: devices::Devices,
    tracks: [Track; 4],
    drum_gains: [[u8; 6]; 2],
    banks: [banks::BankView; 4],
    destination: Option<banks::Destination>,
    undo_copy: Option<(usize, u8, wavegraph::SlotSnapshot)>,
    number_edit: Option<number::NumberEdit>,
    selected: Selection,
    bass: [BassEdit; 2],
    controls_909: Controls909,
    playing: bool,
    drag: Option<Drag>,
    error: Option<String>,
}

impl Panel {
    pub(crate) fn new(editor: &Editor) -> Result<Self, String> {
        let playback = editor.playback();
        let track = |t: usize| -> Result<Track, String> {
            let id = TRACKS[t];
            let binding = editor
                .track_binding(id)
                .ok_or_else(|| format!("missing WG-338 track {}", id.number()))?;
            let alias = editor
                .node_alias(binding.voice)
                .expect("resolved instrument");
            let index = editor
                .patterns()
                .iter()
                .position(|p| {
                    p.node == binding.voice
                        && p.kind == ["tb303", "tb303", "tr808", "tr909"][t]
                        && !p.steps.is_empty()
                        && p.steps.len().is_multiple_of(STEPS)
                })
                .ok_or_else(|| format!("WG-338 requires a {alias} pattern in complete bars"))?;
            let knobs = match t {
                0 | 1 => Vec::with_capacity(rack::DIALS.len()),
                2 => {
                    let sound = playback
                        .instrument_controls(binding.voice)
                        .ok_or("missing 808 controls")?;
                    wavegraph_808::TIMBRE_DIALS
                        .map(|c| Knob::drum808(c, sound))
                        .into()
                }
                _ => Vec::with_capacity(Parameter909::ALL.len()),
            };
            Ok(Track {
                binding,
                pattern: index,
                knobs,
                square: false,
                muffler: 0,
            })
        };
        let mut tracks = [track(0)?, track(1)?, track(2)?, track(3)?];
        let controls_909 = playback
            .tr909_controls(tracks[3].binding.voice)
            .ok_or("missing 909 controls")?;
        tracks[3]
            .knobs
            .extend(Parameter909::ALL.map(|p| Knob::drum909(p, controls_909)));
        let bass = core::array::from_fn(|track| {
            let pattern = &editor.patterns()[tracks[track].pattern];
            let performance = playback
                .bass_performance(pattern.node)
                .expect("bound 303 performance");
            tracks[track].show_bass(performance.effective_program());
            let initial = pattern.steps.iter().find_map(|s| s.first());
            BassEdit::new(initial.map_or(48, |n| n.number), pattern.node, performance)
        });
        let view = RackView::default();
        let layout = RackLayout::for_view(view, RackSizing::default());
        let devices = devices::Devices::new(editor, layout, tracks.each_ref().map(|t| t.binding));
        Ok(Self {
            sources: alloc::sync::Arc::new(crate::patterns::banks()),
            files: files::Files::default(),
            page: layout,
            layout,
            artwork: layout.authored(),
            sizing: RackSizing::default(),
            view,
            window_size: (RACK_WIDTH, view.height()),
            tracks,
            drum_gains: [[64; 6]; 2],
            controls_909,
            banks: Default::default(),
            number_edit: None,
            selected: Selection::default(),
            bass,
            playing: false,
            drag: None,
            error: None,
            destination: None,
            undo_copy: None,
            sync: Default::default(),
            devices,
        })
    }

    /// State represented by the last frame, for waking the idle window on a control edit.
    pub(crate) fn observed_bass(&self) -> [(u8, Performance); 2] {
        self.bass.each_ref().map(|b| (b.node, b.performance))
    }

    pub(crate) fn observed_909(&self) -> (u8, Controls909) {
        (self.tracks[3].binding.voice, self.controls_909)
    }

    fn sync_instrument_controls(&mut self, playback: &wavegraph::Playback) -> bool {
        if let Some(sound) = playback.instrument_controls(self.tracks[2].binding.voice) {
            for (knob, control) in self.tracks[2]
                .knobs
                .iter_mut()
                .zip(wavegraph_808::TIMBRE_DIALS)
            {
                *knob = Knob::drum808(control, sound);
            }
        }
        for (track, gains) in self.tracks[2..].iter().zip(&mut self.drum_gains) {
            if let Some(sound) = playback.instrument_controls(track.binding.voice) {
                for (cc, gain) in wavegraph::rack::DRUM_GAIN_CCS.zip(gains) {
                    if let Some(level) = sound.value(u16::from(cc)) {
                        *gain = level as u8;
                    }
                }
            }
        }
        if let Some(settings) = playback.tr909_controls(self.tracks[3].binding.voice)
            && settings != self.controls_909
        {
            self.controls_909 = settings;
            for (knob, parameter) in self.tracks[3].knobs.iter_mut().zip(Parameter909::ALL) {
                knob.position = settings.setting(parameter).position();
            }
        }
        let mut face_changed = false;
        for (t, bass) in self.bass.iter_mut().enumerate() {
            let Some(performance) = playback.bass_performance(bass.node) else {
                continue;
            };
            if bass.performance != performance {
                bass.performance = performance;
                let track = &mut self.tracks[t];
                let switches = (track.square, track.muffler);
                track.show_bass(performance.effective_program());
                face_changed |= switches != (track.square, track.muffler);
            }
        }
        face_changed
    }

    pub(crate) fn adopt_window(&mut self, old: &Self) {
        self.sizing = old.sizing;
        self.set_window(old.view, old.window_size.0, old.window_size.1);
        self.place_rows();
        self.set_fm1_connected(old.sync.connected);
    }

    pub(crate) fn layout(&self) -> RackLayout {
        self.layout
    }

    pub(crate) fn artwork(&self) -> RackLayout {
        self.artwork
    }

    pub(crate) fn shell_contains(&self, x: f32, y: f32) -> bool {
        self.layout.window_bounds().contains(x, y)
    }

    pub(crate) fn echo_interval(&self, bpm: u16) -> core::time::Duration {
        self.devices.echo_interval(bpm)
    }

    fn track_knobs(&self, track: usize) -> impl Iterator<Item = Knob> + '_ {
        self.tracks[track].knobs.iter().copied()
    }

    pub(crate) fn editing_number(&self) -> bool {
        self.number_edit.is_some()
    }

    pub(crate) fn folded_effects(&self) -> [bool; 4] {
        self.view.fx_folded
    }

    pub(crate) fn set_window(&mut self, view: RackView, width: f32, height: f32) {
        if self.view != view || self.window_size != (width, height) {
            self.cancel();
            self.window_size = (width, height);
            if self.view != view {
                self.view = view;
                self.place_rows();
            } else {
                self.layout = self.page.in_window(self.window_size);
            }
            self.devices.refresh_layout(self.layout);
        }
    }

    #[cfg(test)]
    pub(crate) fn set_shell_size(&mut self, width: f32, height: f32) {
        self.set_window(self.view, width, height);
    }

    fn place_rows(&mut self) {
        self.page = RackLayout::for_view(self.view, self.sizing);
        self.artwork = self.page.authored();
        self.layout = self.page.in_window(self.window_size);
        self.devices.refresh_layout(self.layout);
    }

    fn toggle_fold(&mut self, track: usize) {
        self.sizing.toggle_fold(track);
        self.place_rows();
    }

    pub(crate) fn resize_cursor(&self, x: f32, y: f32) -> bool {
        self.sync.direction != Some(crate::sync::Direction::Receive)
            && (self.dragging_divider()
                || (self.drag.is_none() && self.layout.divider_at(x, y).is_some()))
    }

    pub(crate) fn dragging_divider(&self) -> bool {
        matches!(self.drag, Some(Drag::Divider(_)))
    }

    pub(crate) fn is_playing(&self) -> bool {
        self.playing
    }

    fn pattern<'a>(&self, editor: &'a Editor, track: usize) -> &'a Pattern {
        let pattern = &editor.patterns()[self.tracks[track].pattern];
        editor
            .slot_pattern(pattern.node, self.visible_slot(track))
            .unwrap_or(pattern)
    }

    fn note(&self, editor: &Editor, at: Selection) -> Option<Note> {
        let step = &self.pattern(editor, at.track).steps[at.step];
        if at.track < 2 {
            step.first().copied()
        } else {
            step.iter()
                .find(|n| lane_pitch(at.track, n.number) == lanes(at.track)[at.lane].0)
                .copied()
        }
    }

    fn write(&mut self, editor: &mut Editor, at: Selection, mode: PaintMode) {
        self.selected = at;
        if at.track < 2 {
            self.bass[at.track].step = at.step;
        }
        let pattern = self.pattern(editor, at.track);
        let replacement = match mode {
            PaintMode::Slide(enabled) => {
                if pattern.slide[at.step] != enabled {
                    self.error = editor
                        .set_slot_slide(pattern.node, self.visible_slot(at.track), at.step, enabled)
                        .err()
                        .map(|e| e.to_string());
                }
                return;
            }
            PaintMode::Accent(enabled) => {
                let existing = self.note(editor, at);
                if !enabled && existing.is_none() {
                    return;
                }
                let mut note = existing.unwrap_or_else(|| self.default_note(at));
                note.velocity = if enabled { 116 } else { 88 };
                Some(note)
            }
            PaintMode::Write(note) => Some(note),
            PaintMode::Clear => None,
            PaintMode::Drum(edit) => edit.hit(),
        };
        let slot = self.visible_slot(at.track);
        if at.track >= 2 {
            let edit = match mode {
                PaintMode::Drum(edit) => edit,
                _ => replacement.map_or(DrumEdit::Erase, DrumEdit::Hit),
            };
            self.error = editor
                .set_drum_edit(
                    pattern.node,
                    slot,
                    at.step,
                    lanes(at.track)[at.lane].0,
                    edit,
                )
                .err()
                .map(|e| e.to_string());
        } else if replacement.as_slice() != pattern.steps[at.step].as_slice() {
            self.error = editor
                .set_slot_step(pattern.node, slot, at.step, replacement.as_slice())
                .err()
                .map(|e| e.to_string());
        }
    }

    fn default_note(&self, at: Selection) -> Note {
        Note {
            number: if at.track < 2 {
                self.bass[at.track].last_pitch
            } else {
                lanes(at.track)[at.lane].0
            },
            velocity: 88,
        }
    }

    fn new_note(&self, editor: &Editor, at: Selection) -> Note {
        self.note(editor, at)
            .unwrap_or_else(|| self.default_note(at))
    }

    fn transpose(&mut self, editor: &mut Editor, delta: i16) {
        let at = self.selected;
        if at.track < 2 {
            let mut note = self.new_note(editor, at);
            note.number = (i16::from(note.number) + delta).clamp(0, 127) as u8;
            self.write(editor, at, PaintMode::Write(note));
            if self.note(editor, at) == Some(note) {
                self.bass[at.track].show(note.number);
            }
        }
    }

    // Choose once on pointer down. Dragging paints the same edit across
    // the lane, even when the stroke crosses existing hits.
    fn toggle_mode(&self, editor: &Editor, at: Selection, accent: bool) -> PaintMode {
        let existing = self.note(editor, at);
        let note = existing.unwrap_or_else(|| self.default_note(at));
        if accent && at.track != 3 {
            PaintMode::Accent(note.velocity < 100)
        } else if at.track >= 2 {
            PaintMode::Drum(DrumEdit::toggle(existing.is_some(), note))
        } else if existing.is_some() {
            PaintMode::Clear
        } else {
            PaintMode::Write(note)
        }
    }

    fn toggle(&mut self, editor: &mut Editor, accent: bool) {
        let at = self.selected;
        let mode = self.toggle_mode(editor, at, accent);
        self.write(editor, at, mode);
    }

    fn slide(&mut self, editor: &mut Editor) {
        let at = self.selected;
        let pattern = self.pattern(editor, at.track);
        if at.track < 2 {
            self.write(editor, at, PaintMode::Slide(!pattern.slide[at.step]));
        }
    }

    fn cc(&mut self, editor: &Editor, track: usize, controller: u8, value: u8) -> bool {
        let result = editor.set_track_control(self.tracks[track].binding.id, controller, value);
        self.error = result.err().map(|e| e.to_string());
        self.error.is_none()
    }

    fn transport(&mut self, editor: &Editor, restart: bool) {
        let result = if restart {
            editor.control().send(MidiCommand::Play)
        } else {
            editor.toggle_transport()
        };
        self.error = result.err().map(|e| e.to_string());
    }

    fn set_drum_gain(&mut self, editor: &Editor, track: usize, lane: usize, x: f32) {
        let b = self.artwork.drum_gain(track, lane);
        let value = midi((x - b.x) / b.width);
        let cc = wavegraph::rack::DRUM_GAIN_CCS.start + lane as u8;
        if self.drum_gains[track - 2][lane] != value && self.cc(editor, track, cc, value) {
            self.drum_gains[track - 2][lane] = value;
        }
    }

    pub(crate) fn press(&mut self, x: f32, y: f32, shift: bool, editor: &mut Editor) -> bool {
        self.drag = None;
        if self.guarding_project() {
            self.guard_press(x, y);
            return true;
        }
        if self.sync.direction == Some(crate::sync::Direction::Receive) {
            return false;
        }
        if self.press_number(x, y, shift, editor) {
            return true;
        }
        let finished = self.finish_number(editor);
        self.press_rack(x, y, shift, editor) || finished
    }

    fn press_rack(&mut self, x: f32, y: f32, shift: bool, editor: &mut Editor) -> bool {
        if self.file_press(x, y, shift) {
            return true;
        }
        if let Some(pair) = self.layout.divider_at(x, y) {
            self.drag = Some(Drag::Divider(DividerDrag::new(
                self.layout,
                self.sizing,
                pair,
                y,
            )));
            return false;
        }
        if Area::at(self.layout, x, y).is_some() {
            match self.devices.press(x, y, shift, editor, self.layout) {
                Ok((dirty, drag)) => {
                    self.error = None;
                    self.drag = drag;
                    return dirty;
                }
                Err(e) => {
                    self.error = Some(e.to_string());
                    return false;
                }
            }
        }
        if self.sync_press(x, y, shift, editor) {
            return true;
        }
        if PLAY.contains(x, y) {
            self.transport(editor, shift);
            return false;
        }
        let at = self.selected;
        let hit = |key| self.layout.inspector_key(key).contains(x, y);
        if at.track < 2 && (hit(MINUS) || hit(PLUS)) {
            let delta = if shift { 12 } else { 1 };
            self.transpose(editor, if hit(MINUS) { -delta } else { delta });
            return true;
        }
        if at.track < 2 && hit(SLIDE) {
            self.slide(editor);
            return true;
        }
        if hit(HIT) {
            self.toggle(editor, false);
            return true;
        }
        if at.track != 3 && hit(ACCENT) {
            self.toggle(editor, true);
            return true;
        }
        let Some((t, (x, y))) = self.layout.face_at(x, y) else {
            return false;
        };
        self.press_face(t, x, y, shift, editor)
    }

    /// Coordinates below are local to the instrument's authored artwork.
    fn press_face(&mut self, t: usize, x: f32, y: f32, shift: bool, editor: &mut Editor) -> bool {
        if t < 2
            && let Some(i) = (0..wavegraph_303::FactoryPreset::ALL.len())
                .find(|&i| self.artwork.preset_key(t, i).contains(x, y))
        {
            self.select_step(editor, t, self.bass[t].step);
            self.recall_preset(t, wavegraph_303::FactoryPreset::ALL[i], editor);
            return true;
        }
        if self.artwork.channel_fx(t).contains(x, y) {
            self.view.fx_folded[t] = !self.view.fx_folded[t];
            self.place_rows();
            return true;
        }
        if self.artwork.fold_button(t).contains(x, y) {
            self.toggle_fold(t);
            return true;
        }
        if self.press_bank(t, x, y, editor) {
            return true;
        }
        let switch = self.artwork.waveform(t);
        if t < 2
            && !self.artwork.collapsed(t)
            && let Some(detent) = (0..3).find(|&d| self.artwork.muffler_switch(t, d).contains(x, y))
        {
            let mode = [
                wavegraph_303::Muffler::Off,
                wavegraph_303::Muffler::One,
                wavegraph_303::Muffler::Two,
            ][usize::from(detent)];
            self.error = editor
                .set_track_303_parameter(
                    self.tracks[t].binding.id,
                    wavegraph_303::Message::Muffler(mode),
                )
                .err()
                .map(|err| err.to_string());
            return true;
        }
        if !self.artwork.collapsed(t) && t < 2 && switch.contains(x, y) {
            let square = x >= switch.x + switch.width * 0.5;
            let waveform = if square {
                wavegraph_303::Waveform::Square
            } else {
                wavegraph_303::Waveform::Sawtooth
            };
            self.error = editor
                .set_track_303_parameter(
                    self.tracks[t].binding.id,
                    wavegraph_303::Message::Waveform(waveform),
                )
                .err()
                .map(|err| err.to_string());
            return true;
        }
        let knob_hit = self.track_knobs(t).enumerate().find(|&(index, _)| {
            if t < 2 {
                return self.artwork.bass_dial(t, index).contains(x, y);
            }
            let (cx, cy) = self.artwork.knob_center(t, index);
            Bounds::new(cx - 22., cy - 20., 44., 43.).contains(x, y)
        });
        if let Some((index, knob)) = knob_hit {
            let instance = self.tracks[t].binding.instrument;
            let capture = match t {
                0 | 1 => dial::Drag::capture(
                    instance,
                    self.bass[t]
                        .performance
                        .effective(self.artwork.bass_dial(t, index).parameter),
                    y,
                )
                .map(|(drag, edit)| (DialCapture::Bass(drag), DialEdit::Bass(edit))),
                2 => editor
                    .playback()
                    .instrument_controls(self.tracks[t].binding.voice)
                    .and_then(|sound| wavegraph_808::TIMBRE_DIALS[index].begin(instance, sound, y))
                    .map(|(drag, edit)| (DialCapture::Drum808(drag), DialEdit::Drum808(edit))),
                3 => editor
                    .instrument_909_controls(instance)
                    .and_then(|controls| {
                        drum_dial::capture(instance, Parameter909::ALL[index], controls, y)
                    })
                    .map(|(drag, edit)| (DialCapture::Drum909(drag), DialEdit::Drum909(edit))),
                _ => None,
            };
            if let Some((drag, begin)) = capture {
                self.dial_edit(editor, begin);
                self.drag = Some(Drag::Dial { row: t, drag });
            } else if t < 2 {
                self.drag = DialMotion::new(knob.position, y).map(|motion| Drag::Knob {
                    track: t,
                    knob: index,
                    motion,
                    sent: knob.midi_value(),
                });
            }
            return false;
        }
        if self.artwork.collapsed(t) {
            return false;
        }
        if t < 2 {
            return self.press_bass(t, x, y, shift, editor);
        }
        if let Some(lane) =
            (0..lanes(t).len()).find(|&lane| self.artwork.drum_gain(t, lane).contains(x, y))
        {
            self.drag = Some(Drag::DrumGain { track: t, lane });
            self.set_drum_gain(editor, t, lane, x);
            return false;
        }
        if let Some(at) = self.artwork.grid_hit(t, self.view_bar(t), x, y) {
            let mode = self.toggle_mode(editor, at, shift);
            self.write(editor, at, mode);
            self.drag = Some(Drag::Grid(at, mode));
            return true;
        }
        false
    }

    pub(crate) fn drag(&mut self, x: f32, y: f32, shift: bool, editor: &mut Editor) -> bool {
        let (x, y) = match self.drag {
            Some(
                Drag::Pitch(t)
                | Drag::BassStep(t, _)
                | Drag::DrumGain { track: t, .. }
                | Drag::Dial { row: t, .. }
                | Drag::Knob { track: t, .. }
                | Drag::Grid(Selection { track: t, .. }, _),
            ) => self.layout.face_point(t, x, y),
            _ => (x, y),
        };
        match self.drag {
            Some(Drag::Divider(drag)) => {
                if drag.update(y, &mut self.sizing) {
                    self.place_rows();
                    return true;
                }
            }
            Some(Drag::Fader(group, b, max)) => {
                self.error = self
                    .devices
                    .fader(group, b, max, x, editor)
                    .err()
                    .map(|e| e.to_string())
            }
            Some(drag @ Drag::Device { .. }) => match self.devices.drag(drag, y, shift, editor) {
                Ok(next) => {
                    self.drag = Some(next);
                    self.error = None;
                }
                Err(e) => self.error = Some(e.to_string()),
            },
            Some(Drag::Pitch(t)) => return self.drag_pitch(t, x, y, editor),
            Some(Drag::BassStep(t, accent)) => return self.drag_bass_step(t, x, y, accent, editor),
            Some(Drag::DrumGain { track, lane }) => self.set_drum_gain(editor, track, lane, x),
            Some(Drag::Dial { row, mut drag }) => {
                if drag
                    .move_to(y, shift)
                    .is_none_or(|edit| self.dial_edit(editor, edit))
                {
                    self.drag = Some(Drag::Dial { row, drag });
                }
            }
            Some(Drag::Knob {
                track,
                knob,
                mut motion,
                mut sent,
            }) => {
                if let Some(next) = motion.move_to(y, shift).map(|value| value.round() as u8)
                    && next != sent
                {
                    let control = self.track_knobs(track).nth(knob).expect("held knob");
                    if !self.cc(editor, track, control.cc, next) {
                        // Keep the previous capture so the next event can retry the edit.
                        return false;
                    }
                    sent = next;
                }
                self.drag = Some(Drag::Knob {
                    track,
                    knob,
                    motion,
                    sent,
                });
            }
            Some(Drag::Grid(start, mode)) => {
                let Some(end) = self.artwork.grid_hit(start.track, start.step / STEPS, x, y) else {
                    return false;
                };
                if start.lane != end.lane || start.step == end.step {
                    return false;
                }
                // Fill skipped columns in either direction, including fast pointer strokes.
                let mut at = start;
                while at.step != end.step {
                    if end.step > at.step {
                        at.step += 1;
                    } else {
                        at.step -= 1;
                    }
                    self.write(editor, at, mode);
                }
                self.drag = Some(Drag::Grid(end, mode));
                return true;
            }
            None => (),
        }
        false
    }

    /// WG-338 applies each live change immediately. Opening or closing a gesture
    /// leaves the program and any playing automation alone.
    pub(crate) fn dial_edit(&mut self, editor: &Editor, edit: DialEdit) -> bool {
        let result = match edit {
            DialEdit::Bass(edit) => match edit.gesture {
                dial::Gesture::Change(setting) => {
                    editor.set_instrument_303_parameter(edit.target.entity, setting)
                }
                _ => return true,
            },
            DialEdit::Drum808(edit) => match edit.gesture {
                Gesture::Change(value) => editor.set_instrument_parameter(
                    edit.target.entity,
                    instrument::Setting {
                        id: edit.target.parameter,
                        value,
                    },
                ),
                _ => return true,
            },
            DialEdit::Drum909(edit) => match edit.gesture {
                Gesture::Change(setting) => {
                    editor.set_instrument_909_parameter(edit.target.entity, setting)
                }
                _ => return true,
            },
        };
        self.error = result.err().map(|error| error.to_string());
        self.error.is_none()
    }

    pub(crate) fn release(&mut self) -> Option<DialEdit> {
        match self.drag.take() {
            Some(Drag::Dial { drag, .. }) => Some(drag.end()),
            _ => None,
        }
    }

    pub(crate) fn cancel(&mut self) -> Option<DialEdit> {
        match self.drag.take() {
            Some(Drag::Dial { drag, .. }) => Some(drag.cancel()),
            _ => None,
        }
    }

    pub(crate) fn key(
        &mut self,
        key: KeyCode,
        modifiers: ModifiersState,
        editor: &mut Editor,
    ) -> bool {
        if self.sync.direction == Some(crate::sync::Direction::Receive) {
            return false;
        }
        if self.number_key(key, modifiers, editor) {
            return true;
        }
        if key == KeyCode::Escape && self.destination.take().is_some() {
            return true;
        }
        let shift = modifiers.shift_key();
        if modifiers.alt_key()
            && !modifiers.intersects(ModifiersState::CONTROL | ModifiersState::SUPER)
            && let Some((t, slot)) = banks::pattern_shortcut(key, shift)
        {
            self.select_bank_slot(editor, t, slot);
            return true;
        }
        if modifiers
            .intersects(ModifiersState::ALT | ModifiersState::SUPER | ModifiersState::CONTROL)
        {
            return false;
        }
        if key == KeyCode::KeyP && self.selected.track < 2 {
            self.cycle_preset(self.selected.track, shift, editor);
            return true;
        }
        let at = self.selected;
        match key {
            KeyCode::Space => self.transport(editor, shift),
            KeyCode::ArrowLeft | KeyCode::ArrowRight => {
                let delta = if key == KeyCode::ArrowRight {
                    1
                } else {
                    STEPS - 1
                };
                let step = self.view_bar(at.track) * STEPS + (at.step + delta) % STEPS;
                self.select_step(editor, at.track, step);
            }
            KeyCode::ArrowUp | KeyCode::ArrowDown if at.track < 2 => {
                let delta = if shift { 12 } else { 1 };
                self.transpose(
                    editor,
                    if key == KeyCode::ArrowUp {
                        delta
                    } else {
                        -delta
                    },
                );
            }
            KeyCode::ArrowUp => self.selected.lane = at.lane.saturating_sub(1),
            KeyCode::ArrowDown => self.selected.lane = (at.lane + 1).min(lanes(at.track).len() - 1),
            KeyCode::Tab => {
                let track = (at.track + if shift { 3 } else { 1 }) % 4;
                let step = if track < 2 {
                    self.bass[track].step
                } else {
                    self.view_bar(track) * STEPS + at.step % STEPS
                };
                self.selected = Selection {
                    track,
                    lane: 0,
                    step,
                };
            }
            KeyCode::Delete | KeyCode::Backspace if shift && at.track >= 2 => {
                self.write(editor, at, PaintMode::Drum(DrumEdit::Inherit))
            }
            KeyCode::Delete | KeyCode::Backspace => self.write(editor, at, PaintMode::Clear),
            KeyCode::Enter => self.toggle(editor, false),
            KeyCode::KeyS => self.slide(editor),
            KeyCode::KeyA if at.track != 3 => self.toggle(editor, true),
            _ => return false,
        }
        key != KeyCode::Space
    }
}

#[cfg(test)]
impl Panel {
    fn wait_for_controls(&mut self, editor: &Editor, ready: impl Fn(&Self) -> bool) {
        use core::time::Duration;
        use std::time::Instant;
        let start = Instant::now();
        loop {
            self.sync_instrument_controls(&editor.playback());
            if ready(self) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "control edit was not submitted"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph::{Host, OutputMode, RACK_3389};
    use wavegraph_303::{Message as BassMessage, Parameter};

    #[test]
    fn a_fine_cutoff_drag_targets_the_captured_303_during_clip_automation()
    -> Result<(), Box<dyn core::error::Error>> {
        check_filter_drag(Parameter::Cutoff, Parameter::Resonance)
    }

    #[test]
    fn a_fine_resonance_drag_targets_the_captured_303_during_clip_automation()
    -> Result<(), Box<dyn core::error::Error>> {
        check_filter_drag(Parameter::Resonance, Parameter::Cutoff)
    }

    #[test]
    fn a_fine_env_mod_drag_leaves_decay_automated() -> Result<(), Box<dyn core::error::Error>> {
        check_filter_drag(Parameter::EnvMod, Parameter::Decay)
    }

    #[test]
    fn a_fine_decay_drag_leaves_env_mod_automated() -> Result<(), Box<dyn core::error::Error>> {
        check_filter_drag(Parameter::Decay, Parameter::EnvMod)
    }

    fn check_filter_drag(
        parameter: Parameter,
        other: Parameter,
    ) -> Result<(), Box<dyn core::error::Error>> {
        use wavegraph::{ClipEvent, MidiMessage};
        use wavegraph_core::parameter::ParameterOwner;
        let mut banks = crate::patterns::banks();
        banks[0].clips[0].events.clear();
        banks[1].clips[0].events = [parameter, other]
            .map(|p| ClipEvent {
                tick: 0,
                message: MidiMessage::Control(p.cc(), 64),
            })
            .to_vec();
        let source = RACK_3389
            .replace("ch=2 ", "ch=1 ")
            .replace("harmony", "high");
        let (host, mut editor) =
            Host::start_with_track_banks(&source, 122, OutputMode::Headless, banks)?;
        let mut panel = Panel::new(&editor)?;
        let first = panel.bass[0].performance;
        editor.control().send(MidiCommand::Play)?;
        panel.wait_for_controls(&editor, |p| {
            p.bass[1].performance.owner(parameter) == ParameterOwner::Clip
        });
        let index = rack::DIALS
            .iter()
            .position(|&(_, p)| p == parameter)
            .expect("rack dial");
        let dial = panel.artwork.bass_dial(1, index);
        let (x, y) = panel
            .layout
            .face_fit(1)
            .to_surface(dial.center.0.into(), dial.center.1.into());
        let (x, y) = (x as f32, y as f32);
        panel.press(x, y, false, &mut editor);
        let Some(DialEdit::Bass(end)) = panel.release() else {
            return Err("expected 303 dial release".into());
        };
        assert_eq!(end.gesture, dial::Gesture::End);
        assert_eq!(end.target.parameter, parameter);
        assert_eq!(
            end.target.entity,
            InstrumentId::parse("tb303.2").expect("instance ID")
        );
        assert_eq!(
            panel.bass[1].performance.owner(parameter),
            ParameterOwner::Clip
        );
        let before = panel.control_values(&editor, &editor.playback());
        panel.press(x, y, false, &mut editor);
        panel.selected.track = 0;
        panel.drag(x - 300.0, y - 1.0, true, &mut editor);
        panel.wait_for_controls(&editor, |p| {
            p.bass[1].performance.owner(parameter) == ParameterOwner::Manual
        });
        let edited = panel.bass[1].performance.base().message(parameter);
        match edited {
            BassMessage::CutoffHz(hz) => {
                let [low, high] = [64, 65].map(|i| f32::from(Parameter::MIDI_CUTOFF[i]));
                assert!((hz - (low + 0.12 * (high - low))).abs() < 0.001);
            }
            BassMessage::Resonance(amount) => assert!((amount - 64.12 / 127.0).abs() < 0.000_001),
            BassMessage::EnvOctaves(octaves) => {
                assert!((octaves - 6.0 * (64.12 / 127.0)).abs() < 0.000_001);
            }
            BassMessage::DecaySeconds(seconds) => {
                assert!((seconds - (0.05 + 1.95 * (64.12 / 127.0))).abs() < 0.000_001);
            }
            _ => return Err("expected a filter edit".into()),
        }
        assert_eq!(panel.bass[1].performance.owner(other), ParameterOwner::Clip);
        assert_eq!(
            panel.bass[1].performance.effective(other),
            other.message(64)
        );
        let after = panel.control_values(&editor, &editor.playback());
        assert_eq!(
            before.position(1, index).round(),
            after.position(1, index).round()
        );
        assert!(Control::Dial(1, index).changed(&before, &after));
        assert_eq!(panel.bass[0].performance, first);
        let Some(DialEdit::Bass(cancel)) = panel.cancel() else {
            return Err("expected 303 dial cancellation".into());
        };
        assert_eq!(cancel.target, end.target);
        assert_eq!(cancel.gesture, dial::Gesture::Cancel);
        assert!(panel.release().is_none());
        editor.control().send(MidiCommand::Stop)?;
        panel.wait_for_controls(&editor, |p| {
            p.bass[1].performance.owner(parameter) == ParameterOwner::Program
        });
        assert_eq!(panel.bass[1].performance.effective(parameter), edited);
        assert!(
            editor
                .set_instrument_303_parameter(
                    InstrumentId::parse("tb303.3").expect("missing instance"),
                    BassMessage::CutoffHz(750.0)
                )
                .is_err()
        );
        host.shutdown()?;
        Ok(())
    }

    fn click(panel: &mut Panel, editor: &mut Editor, bounds: Bounds) {
        assert!(panel.press(
            bounds.x + bounds.width * 0.5,
            bounds.y + bounds.height - 2.,
            false,
            editor,
        ));
        panel.release();
    }

    #[test]
    fn divider_drag_transfers_height_and_survives_resize() -> Result<(), Box<dyn core::error::Error>>
    {
        let (host, mut editor) = Host::start_with_track_banks(
            RACK_3389,
            122,
            OutputMode::Headless,
            crate::patterns::banks(),
        )?;
        let mut panel = Panel::new(&editor)?;
        let original = panel.layout();
        // Track edges are rounded to logical f32 coordinates after solving.
        let close = |actual: f32, expected: f32| {
            assert!((actual - expected).abs() < 0.001, "{actual} vs {expected}");
        };
        for upper in 0..3 {
            let (gap, pair) = original
                .divider(upper)
                .expect("divider between open editors");
            assert_eq!(pair, [upper, upper + 1]);
            let (x, y) = (gap.x + 1., gap.y + gap.height * 0.5);
            assert!(panel.resize_cursor(x, y));
            panel.press(x, y, false, &mut editor);
            assert!(panel.drag(x, y + 12., false, &mut editor));
            let adjusted = panel.layout();
            for track in 0..4 {
                let delta = if track == upper {
                    12.
                } else if track == upper + 1 {
                    -12.
                } else {
                    0.
                };
                close(
                    adjusted.split_heights[track],
                    original.split_heights[track] + delta,
                );
            }
            // Deliberate overshoot folds the shrinking row alone. Pulling the
            // same handle back before release restores the previous split.
            assert!(panel.drag(x, y + 500., false, &mut editor));
            assert_eq!(panel.sizing.folded, core::array::from_fn(|i| i == pair[1]));
            for track in 0..4 {
                if !pair.contains(&track) {
                    close(panel.layout().row_height(track), original.row_height(track));
                }
            }
            assert!(panel.drag(x, y + 12., false, &mut editor));
            assert_eq!(panel.layout(), adjusted);
            panel.release();
            assert!(!panel.resize_cursor(x, y));
            panel.set_shell_size(RACK_WIDTH + 270., original.height);
            panel.set_shell_size(RACK_WIDTH, original.height);
            assert_eq!(panel.layout(), adjusted);
            panel.press(x, y + 12., false, &mut editor);
            panel.drag(x, y, false, &mut editor);
            panel.release();
            for track in 0..4 {
                close(panel.layout().top(track), original.top(track));
                close(panel.layout().row_height(track), original.row_height(track));
            }
        }
        // A fixed strip between two open editors keeps its height.
        click(&mut panel, &mut editor, original.fold_button(1));
        let folded = panel.layout();
        let (gap, pair) = folded.divider(0).expect("divider across the folded strip");
        assert_eq!(pair, [0, 2]);
        let y = gap.y + 4.;
        panel.press(200., y, false, &mut editor);
        panel.drag(200., y - 10., false, &mut editor);
        close(panel.layout().row_height(1), folded.row_height(1));
        close(panel.layout().row_height(3), folded.row_height(3));
        // The intervening strip stays adjacent as the master consumes any
        // height its width-limited neighbors cannot use.
        close(
            panel.layout().top(1),
            panel.layout().top(0) + panel.layout().row_height(0) + f32::from(layout::GAP),
        );
        host.shutdown()?;
        Ok(())
    }

    #[test]
    fn resizing_keeps_manual_folds_and_strip_controls_live()
    -> Result<(), Box<dyn core::error::Error>> {
        let (host, mut editor) = Host::start_with_track_banks(
            RACK_3389,
            122,
            OutputMode::Headless,
            crate::patterns::banks(),
        )?;
        let mut panel = Panel::new(&editor)?;
        let wide = panel.layout();
        click(&mut panel, &mut editor, wide.bank_key(0, 1));
        click(&mut panel, &mut editor, wide.bass_step(0, 15));
        click(&mut panel, &mut editor, wide.bass_key(0, 1));
        let saved = panel.bass_note(&editor, 0);
        click(&mut panel, &mut editor, wide.fold_button(0));
        let folded = panel.layout();
        assert!(folded.collapsed(0));
        assert!(folded.split_heights[2] > wide.split_heights[2]);
        assert!((folded.row_height(2) - wide.row_height(2)).abs() < 0.001);
        let cutoff = panel.tracks[0].knobs[1].midi_value();
        let (x, y) = folded.knob_center(0, 1);
        panel.press(x, y, false, &mut editor);
        panel.drag(x, y - 2., false, &mut editor);
        panel.wait_for_controls(&editor, |p| p.tracks[0].knobs[1].midi_value() == cutoff + 2);
        panel.set_shell_size(RACK_WIDTH + 140., wide.height + 80.);
        assert!(panel.drag.is_none());
        assert!(panel.layout().collapsed(0));
        assert!((1..4).all(|i| !panel.layout().collapsed(i)));
        panel.set_shell_size(RACK_WIDTH, wide.height);
        assert_eq!(panel.layout(), folded);
        assert!(panel.layout().collapsed(0));
        assert!((1..4).all(|i| !panel.layout().collapsed(i)));
        let toggle_bass = panel.layout().fold_button(0);
        click(&mut panel, &mut editor, toggle_bass);
        assert_eq!(panel.visible_slot(0), 1);
        assert_eq!(panel.bass_step_index(0), 15);
        assert_eq!(panel.bass_note(&editor, 0), saved);
        for track in 0..4 {
            let fold = panel.artwork.fold_button(track);
            let (x, y) = panel
                .layout()
                .face_fit(track)
                .to_surface((fold.x + 8.).into(), (fold.y + 8.).into());
            assert!(panel.press(x as f32, y as f32, false, &mut editor));
            panel.release();
        }
        let strips = panel.layout();
        assert!((0..4).all(|track| strips.collapsed(track)));
        click(&mut panel, &mut editor, strips.bank_key(3, 6));
        assert_eq!(panel.visible_slot(3), 6);
        click(&mut panel, &mut editor, strips.fold_button(3));
        assert!(!panel.layout().collapsed(3));
        assert!((0..3).all(|track| panel.layout().collapsed(track)));

        let lane = panel.layout().lane_key(1);
        click(&mut panel, &mut editor, lane);
        assert!(!panel.sync.enabled[1]);
        panel.set_fm1_connected(true);
        let receive = panel.layout().sync_button(sync_controls::RECEIVE);
        click(&mut panel, &mut editor, receive);
        assert!(matches!(
            panel.take_sync_job(),
            Some(crate::sync::Job::Receive)
        ));
        host.shutdown()?;
        Ok(())
    }

    #[test]
    fn bass_keys_edit_pitch_independently_of_time_and_remember_both_racks()
    -> Result<(), Box<dyn core::error::Error>> {
        let (host, mut editor) = Host::start_with_editor(RACK_3389, 122, OutputMode::Headless)?;
        let mut panel = Panel::new(&editor)?;
        let layout = panel.layout();
        for track in &panel.tracks[..2] {
            assert_eq!(track.knobs[6].name, "OVERDRIVE");
            let ccs: Vec<_> = track.knobs.iter().map(|k| k.cc).collect();
            assert_eq!(ccs, [104, 74, 71, 12, 75, 16, 17]);
        }
        for (track, detent) in [(0, 2), (1, 1), (0, 0)] {
            let other = 1 - track;
            let previous = panel.tracks[other].muffler;
            click(
                &mut panel,
                &mut editor,
                layout.muffler_switch(track, detent),
            );
            panel.wait_for_controls(&editor, |p| p.tracks[track].muffler == detent);
            assert_eq!(panel.tracks[other].muffler, previous);
        }

        let wave = layout.waveform(0);
        assert!(panel.press(wave.x + wave.width - 2., wave.y + 2., false, &mut editor));
        panel.wait_for_controls(&editor, |p| p.tracks[0].square);
        assert!(panel.press(wave.x + wave.width - 2., wave.y + 2., false, &mut editor));
        assert!(panel.tracks[0].square);
        assert!(panel.press(wave.x + 2., wave.y + 2., false, &mut editor));
        panel.wait_for_controls(&editor, |p| !p.tracks[0].square);

        // Selecting an empty step leaves it silent. Choose its upper C, then
        // select a lower note and come back: the right-hand C must stay visible.
        click(&mut panel, &mut editor, layout.bass_step(0, 1));
        assert!(panel.bass_note(&editor, 0).is_none());
        let base = panel.bass_octave(0);
        click(&mut panel, &mut editor, layout.bass_key(0, 12));
        assert_eq!(
            panel.bass_note(&editor, 0).map(|n| n.number),
            Some(base + 12)
        );
        click(&mut panel, &mut editor, layout.bass_step(0, 0));
        click(&mut panel, &mut editor, layout.bass_step(0, 1));
        assert_eq!(panel.bass_octave(0), base);

        // A sharp wins hit-testing over the natural underneath, while pitch
        // entry preserves both the programmed velocity and the outgoing slide.
        click(
            &mut panel,
            &mut editor,
            layout.bass_action(0, BassAction::Accent),
        );
        click(
            &mut panel,
            &mut editor,
            layout.bass_action(0, BassAction::Slide),
        );
        click(&mut panel, &mut editor, layout.bass_key(0, 1));
        let note = panel.bass_note(&editor, 0).ok_or("missing sharp")?;
        assert_eq!((note.number, note.velocity), (base + 1, 116));
        assert!(panel.pattern(&editor, 0).slide[1]);

        click(&mut panel, &mut editor, layout.bass_step(1, 4));
        assert!(panel.bass_note(&editor, 1).is_none());
        let other_base = panel.bass_octave(1);
        click(
            &mut panel,
            &mut editor,
            layout.bass_action(1, BassAction::OctaveUp),
        );
        click(&mut panel, &mut editor, layout.bass_key(1, 11));
        assert_eq!(
            panel.bass_note(&editor, 1).map(|n| n.number),
            Some(other_base + 23)
        );
        click(
            &mut panel,
            &mut editor,
            layout.bass_action(1, BassAction::Rest),
        );
        assert!(panel.bass_note(&editor, 1).is_none());
        assert_eq!(panel.bass_octave(1), other_base + 12);
        panel.key(KeyCode::Tab, ModifiersState::SHIFT, &mut editor);
        assert_eq!((panel.selected.track, panel.selected.step), (0, 1));
        assert_eq!(panel.bass_note(&editor, 0), Some(note));
        panel.key(KeyCode::Tab, ModifiersState::empty(), &mut editor);
        assert_eq!((panel.selected.track, panel.selected.step), (1, 4));

        // Bases reach MIDI 120. Only C through G are writable there.
        for _ in 0..12 {
            click(
                &mut panel,
                &mut editor,
                layout.bass_action(1, BassAction::OctaveUp),
            );
        }
        assert_eq!(panel.bass_octave(1), 120);
        click(&mut panel, &mut editor, layout.bass_key(1, 12));
        assert!(panel.bass_note(&editor, 1).is_none());
        click(&mut panel, &mut editor, layout.bass_key(1, 7));
        assert_eq!(panel.bass_note(&editor, 1).map(|n| n.number), Some(127));
        host.shutdown()?;
        Ok(())
    }

    #[test]
    fn bass_pitch_and_slide_on_bar_two_stay_in_the_selected_slot()
    -> Result<(), Box<dyn core::error::Error>> {
        let (host, mut editor) = Host::start_with_track_banks(
            RACK_3389,
            122,
            OutputMode::Headless,
            crate::patterns::banks(),
        )?;
        let mut panel = Panel::new(&editor)?;
        let layout = panel.layout();
        let original = panel.pattern(&editor, 0).clone();
        click(&mut panel, &mut editor, layout.bank_key(0, 1));
        let untouched = panel.pattern(&editor, 0).clone();
        click(&mut panel, &mut editor, layout.bar_arrow(0, true));
        click(&mut panel, &mut editor, layout.bass_step(0, 3));
        assert_eq!(panel.selected.step, 19);
        let pitch = panel.bass_octave(0) + 1;
        click(&mut panel, &mut editor, layout.bass_key(0, 1));
        click(
            &mut panel,
            &mut editor,
            layout.bass_action(0, BassAction::Slide),
        );
        let edited = panel.pattern(&editor, 0);
        assert_eq!(edited.steps[19].first().map(|n| n.number), Some(pitch));
        assert_ne!(edited.slide[19], untouched.slide[19]);
        assert_eq!(edited.steps[..STEPS], untouched.steps[..STEPS]);
        assert_eq!(edited.slide[..STEPS], untouched.slide[..STEPS]);
        click(&mut panel, &mut editor, layout.bank_key(0, 0));
        assert_eq!(*panel.pattern(&editor, 0), original);
        click(&mut panel, &mut editor, layout.bank_key(0, 1));
        click(&mut panel, &mut editor, layout.bar_arrow(0, true));
        assert_eq!(panel.bass_note(&editor, 0).map(|n| n.number), Some(pitch));
        host.shutdown()?;
        Ok(())
    }

    #[test]
    fn drum_lane_faders_follow_the_scaled_face_and_leave_steps_alone()
    -> Result<(), Box<dyn core::error::Error>> {
        let (host, mut editor) = Host::start_with_editor(RACK_3389, 122, OutputMode::Headless)?;
        let mut panel = Panel::new(&editor)?;
        panel.set_shell_size(1536., 940.);
        for track in 2..4 {
            let pattern = panel.pattern(&editor, track).clone();
            let fit = panel.layout.face_fit(track);
            for lane in 0..6 {
                let b = panel.artwork.drum_gain(track, lane);
                let y = f64::from(b.y + b.height * 0.5);
                let (x, sy) = fit.to_surface(f64::from(b.x + 1.), y);
                panel.press(x as f32, sy as f32, false, &mut editor);
                let (x, _) = fit.to_surface(f64::from(b.x + b.width + 20.), y);
                panel.drag(x as f32, sy as f32, false, &mut editor);
                panel.release();
                assert_eq!(panel.drum_gains[track - 2][lane], 127);
                assert_eq!(
                    panel.drum_gains[track - 2]
                        .get(lane + 1)
                        .copied()
                        .unwrap_or(64),
                    64
                );
            }
            assert_eq!(*panel.pattern(&editor, track), pattern);
        }
        host.shutdown()?;
        Ok(())
    }

    #[test]
    fn external_808_edits_and_pointer_capture_use_the_bound_instance()
    -> Result<(), Box<dyn core::error::Error>> {
        let source = RACK_3389.to_owned()
            + "
node spare tr808 track=5 instance=tr808.2 strip=sparestrip mix=sparemix.a ch=3 snappy=23
node sparestrip strip
node sparemix mixer4
connect spare.out sparestrip.in
connect spare.kick sparestrip.key
connect sparestrip.out sparemix.a
connect spare.out sparemix.b
connect spare.out sparemix.c
connect spare.out sparemix.d";
        let (host, mut editor) = Host::start_with_editor(&source, 122, OutputMode::Headless)?;
        let mut panel = Panel::new(&editor)?;
        let control = wavegraph_808::TIMBRE_DIALS[3];
        let spare = editor
            .track_binding(wavegraph::TrackId::new(5).expect("track"))
            .expect("spare");
        let row = panel.tracks[2].binding;
        editor.set_instrument_parameter(row.instrument, control.setting(40.))?;
        panel.wait_for_controls(&editor, |p| p.tracks[2].knobs[3].midi_value() == 40);

        let (x, y) = panel.layout().knob_center(2, 3);
        panel.press(x, y, false, &mut editor);
        panel.key(KeyCode::Tab, ModifiersState::empty(), &mut editor);
        panel.drag(x, y - 12., false, &mut editor);
        let Some(DialEdit::Drum808(end)) = panel.release() else {
            return Err("expected an 808 dial release".into());
        };
        assert_eq!(end.target.entity, row.instrument);
        assert_eq!(end.target.parameter, control.id);
        panel.wait_for_controls(&editor, |p| p.tracks[2].knobs[3].midi_value() == 52);
        assert_eq!(
            editor
                .playback()
                .instrument_controls(spare.voice)
                .expect("spare sound")
                .value(control.id),
            Some(23.)
        );
        host.shutdown()?;
        Ok(())
    }

    #[test]
    fn snare_drag_stays_with_the_second_909_across_track_selection()
    -> Result<(), Box<dyn core::error::Error>> {
        use wavegraph_909::Setting;
        // Move the factory kit and its cables to the second ID. Both kits
        // receive MIDI on channel four.
        let source = RACK_3389.replace("tr909.1", "tr909.2")
            + "
node spare tr909 track=5 instance=tr909.1 strip=sparestrip mix=sparemix.a ch=4 decay=83
node sparestrip strip
node sparemix mixer4
connect spare.out sparestrip.in
connect spare.kick sparestrip.key
connect sparestrip.out sparemix.a
connect spare.kick sparemix.b
connect spare.out sparemix.c
connect spare.out sparemix.d";
        let (host, mut editor) = Host::start_with_editor(&source, 122, OutputMode::Headless)?;
        let mut panel = Panel::new(&editor)?;
        let first = InstrumentId::parse("tr909.1").expect("instance");
        let second = InstrumentId::parse("tr909.2").expect("instance");
        let first_node = editor.instrument_binding(first).expect("first kit").voice;
        let playback = editor.playback();
        let before = playback
            .tr909_controls(first_node)
            .expect("first kit controls");
        let second_before = panel.controls_909;
        assert_eq!(
            before.setting(Parameter909::SnareDecay),
            Setting::SnareDecay(83)
        );
        assert_eq!(
            second_before.setting(Parameter909::SnareDecay),
            Setting::SnareDecay(55)
        );

        panel.key(KeyCode::Tab, ModifiersState::SHIFT, &mut editor);
        assert_eq!(panel.selected.track, 3);
        let (x, y) = panel.layout().knob_center(3, 2);
        panel.press(x, y, false, &mut editor);
        panel.key(KeyCode::Tab, ModifiersState::empty(), &mut editor);
        assert_eq!(panel.selected.track, 0);
        panel.drag(x, y + 160., false, &mut editor);
        let Some(DialEdit::Drum909(end)) = panel.release() else {
            return Err("expected 909 dial release".into());
        };
        assert_eq!(end.target.entity, second);
        assert_eq!(end.target.parameter, Parameter909::SnareDecay);
        assert_eq!(end.gesture, Gesture::End);
        assert!(panel.dial_edit(&editor, DialEdit::Drum909(end)));
        panel.wait_for_controls(&editor, |p| {
            p.controls_909.setting(Parameter909::SnareDecay) == Setting::SnareDecay(0)
        });
        assert_eq!(editor.playback().tr909_controls(first_node), Some(before));
        for sibling in [
            Parameter909::KickTune,
            Parameter909::KickDecay,
            Parameter909::ClapDecay,
        ] {
            assert_eq!(
                panel.controls_909.setting(sibling),
                second_before.setting(sibling)
            );
        }
        // A controller can move the voice after the last redraw. Start a fine drag
        // from that sounding frequency and keep the sub-MIDI change on readback.
        let external_hz = 50.0;
        editor.set_instrument_909_parameter(second, Setting::KickTuneHz(external_hz))?;
        let start = std::time::Instant::now();
        while editor
            .instrument_909_controls(second)
            .expect("bound kit")
            .kick_hz()
            != external_hz
        {
            assert!(
                start.elapsed() < core::time::Duration::from_secs(3),
                "tuning edit was not submitted"
            );
            std::thread::sleep(core::time::Duration::from_millis(2));
        }
        assert_eq!(panel.controls_909.kick_hz(), 49.5);
        let (x, y) = panel.layout().knob_center(3, 0);
        panel.press(x, y, false, &mut editor);
        panel.drag(x, y - 1., true, &mut editor);
        panel.wait_for_controls(&editor, |p| p.controls_909.kick_hz() > external_hz);
        assert!(panel.controls_909.kick_hz() < external_hz + 0.25);
        assert_eq!(panel.controls_909.midi_value(Parameter909::KickTune), 66);
        assert!(panel.tracks[3].knobs[0].position > 66.);
        let Some(DialEdit::Drum909(cancel)) = panel.cancel() else {
            return Err("expected 909 dial cancellation".into());
        };
        assert_eq!(cancel.target.entity, second);
        assert_eq!(cancel.target.parameter, Parameter909::KickTune);
        assert_eq!(cancel.gesture, Gesture::Cancel);
        assert!(panel.release().is_none());
        assert_eq!(editor.playback().tr909_controls(first_node), Some(before));
        for id in ["tb303.1", "tr909.3"] {
            let result = editor.set_instrument_909_parameter(
                InstrumentId::parse(id).expect("instance"),
                Setting::ClapDecay(50),
            );
            assert_eq!(
                result.expect_err("invalid target").kind(),
                std::io::ErrorKind::InvalidInput
            );
        }
        host.shutdown()?;
        Ok(())
    }

    #[test]
    fn four_909_dials_edit_the_sounding_kit_in_open_and_folded_rows()
    -> Result<(), Box<dyn core::error::Error>> {
        let (host, mut editor) = Host::start_with_editor(RACK_3389, 122, OutputMode::Headless)?;
        let mut panel = Panel::new(&editor)?;
        let initial = panel.controls_909;
        assert_eq!(initial.midi_value(Parameter909::KickTune), 64);
        assert_eq!(initial.midi_value(Parameter909::KickDecay), 70);
        for (index, parameter) in Parameter909::ALL.into_iter().enumerate() {
            if index == 2 {
                let fold = panel.layout().fold_button(3);
                click(&mut panel, &mut editor, fold);
                assert!(panel.layout().collapsed(3));
            }
            let before = panel.controls_909;
            let (x, y) = panel.layout().knob_center(3, index);
            panel.press(x, y, false, &mut editor);
            panel.drag(x, y - 250., false, &mut editor);
            panel.release();
            panel.wait_for_controls(&editor, |p| p.controls_909.midi_value(parameter) == 127);
            assert_eq!(panel.tracks[3].knobs[index].midi_value(), 127);
            for sibling in Parameter909::ALL {
                if sibling != parameter {
                    assert_eq!(
                        panel.controls_909.midi_value(sibling),
                        before.midi_value(sibling)
                    );
                }
            }
        }
        // Older patches send CC 75 for all three decays. The panel follows the audio.
        editor.set_track_control(panel.tracks[3].binding.id, 75, 32)?;
        panel.wait_for_controls(&editor, |p| {
            p.tracks[3].knobs[1..].iter().all(|k| k.midi_value() == 32)
        });
        assert_eq!(panel.tracks[3].knobs[0].midi_value(), 127);
        host.shutdown()?;
        Ok(())
    }

    #[test]
    fn knob_drags_reuse_the_faceplate_and_step_strokes_preserve_other_lanes()
    -> Result<(), Box<dyn core::error::Error>> {
        let (host, mut editor) = Host::start_with_editor(RACK_3389, 122, OutputMode::Headless)?;
        let mut panel = Panel::new(&editor)?;
        let layout = panel.layout();

        let cutoff = panel.tracks[0].knobs[1].midi_value();
        let (x, y) = layout.knob_center(0, 1);
        assert!(!panel.press(x, y, false, &mut editor));
        assert!(!panel.drag(x, y - 12., false, &mut editor));
        panel.wait_for_controls(&editor, |p| {
            p.tracks[0].knobs[1].midi_value() == cutoff + 12
        });
        panel.release();

        // A single pointer event can cross several drum cells. The 808 snare
        // and closed hat on step five must survive painting the kick lane.
        let first = layout.cell(2, 0, 2);
        let last = layout.cell(2, 0, 5);
        assert!(panel.press(first.x + 2., first.y + 2., false, &mut editor));
        assert!(panel.drag(last.x + 2., last.y + 2., false, &mut editor));
        let pattern = panel.pattern(&editor, 2);
        assert!(
            pattern.steps[2..=5]
                .iter()
                .all(|s| s.iter().any(|n| n.number == 36))
        );
        assert!(pattern.steps[4].iter().any(|n| n.number == 38));
        assert!(pattern.steps[4].iter().any(|n| n.number == 42));
        panel.release();

        // Keyboard and mouse agree about the painted kick. Restoring the
        // original empty cell leaves the other lanes alone.
        click(&mut panel, &mut editor, first);
        assert!(panel.note(&editor, panel.selected).is_none());
        assert!(panel.key(KeyCode::Enter, ModifiersState::empty(), &mut editor));
        assert_eq!(
            panel.note(&editor, panel.selected).map(|n| n.number),
            Some(36)
        );
        assert!(panel.key(KeyCode::Delete, ModifiersState::SHIFT, &mut editor));
        assert!(panel.note(&editor, panel.selected).is_none());
        assert!(
            panel.pattern(&editor, 2).steps[4]
                .iter()
                .any(|n| n.number == 42)
        );

        // Outgoing slide is editable even at the loop boundary.
        click(&mut panel, &mut editor, layout.bass_step(0, 15));
        let was_sliding = panel.pattern(&editor, 0).slide[15];
        click(
            &mut panel,
            &mut editor,
            layout.bass_action(0, BassAction::Slide),
        );
        assert_eq!(panel.pattern(&editor, 0).slide[15], !was_sliding);
        assert!(panel.press(
            number::TEMPO.x + 2.,
            number::TEMPO.y + 2.,
            true,
            &mut editor
        ));
        assert_eq!(editor.tempo(), 132);
        host.shutdown()?;
        Ok(())
    }
}
