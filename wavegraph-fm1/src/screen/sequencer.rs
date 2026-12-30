//! Single-bar clip preview. Rebuild the note and controller lanes on a bar or slot
//! change; the running playhead repaints just its old and new columns.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "Grid coordinates fit the 240-pixel panel and clips are bounded to 512 ticks."
)]

use super::TextGrid;
use super::{PanelColors, drums, mixer::Band, style::ACID_LANES};
use crate::{
    bass::CC_SLIDE,
    instrument::{GuitarMode, Part},
    sequencer::{
        BankPosition, Position, SeqPage,
        edit::{Address, EDITS, Step, Suppressed, polyphonic},
        pattern::{BAR, Clip, SLOTS, Slot},
        save::SaveStatus,
    },
};
use fm1_graphics::Rgb565;
use fm1_graphics::embedded_graphics::{
    pixelcolor::raw::ToBytes,
    prelude::{Point, Size},
    text::Alignment,
};
use fm1_rticx::{
    bsp::display::{AsyncDisplay, Display, Error},
    time::Clock,
};
use wavegraph_909::Voice;
use wavegraph_dsp::midi::MidiMessage;
use wavegraph_ui::{embedded::rgb565, palette};

const LEFT: usize = 48;
const TOP: usize = 48;
const WIDTH: usize = 12;
const HEIGHT: usize = 160;
const HALF: usize = HEIGHT / 2;
const DRUM_ROW_HEIGHT: usize = 22;
pub(super) const ROLL_ROWS: core::ops::Range<u16> = TOP as u16..(TOP + HEIGHT) as u16;
pub(super) fn drum_label(part: Part, v: Voice) -> &'static str {
    match v {
        Voice::Kick => "KICK",
        Voice::Snare => "SNARE",
        Voice::Clap => "CLAP",
        Voice::ClosedHat => "CL HH",
        Voice::OpenHat => "OP HH",
        Voice::Ride if part == Part::Tr808 => "COWBELL",
        Voice::Ride => "RIDE",
    }
}

#[derive(Clone, Copy, Default)]
struct Cell {
    gate: u8,
    accent: bool,
    slide: bool,
}

struct Roll {
    pitches: [u8; 10],
    pitch_count: usize,
    cells: [[Cell; 16]; 10],
    // 7-bit MIDI controls plus a sentinel for an unwritten lane.
    curves: [[u8; 3]; 128],
}

impl Roll {
    fn rows(&self, part: Part) -> usize {
        if part.is_kit() {
            part.pads().len()
        } else {
            self.pitch_count
        }
    }

    fn pitch_row(&self, pitch: u8) -> usize {
        self.pitches[..self.pitch_count]
            .partition_point(|&p| p >= pitch)
            .saturating_sub(1)
    }

    fn read(&mut self, clip: &Clip, at: Address, guitar_mode: GuitarMode) {
        let part = at.part;
        let poly = polyphonic(part, guitar_mode);
        self.cells = [[Cell::default(); 16]; 10];
        self.curves.fill([255; 3]);
        if !part.is_kit() {
            let mut used = [false; 128];
            let mut inherits = false;
            for step in 0..16 {
                let edit = EDITS.playing_step(Address { step, ..at }, guitar_mode);
                inherits |= !edit.edited();
                for note in edit.notes() {
                    used[usize::from(note.number)] = true;
                }
            }
            if inherits {
                for &pitch in clip.pitches {
                    used[usize::from(pitch)] = true;
                }
            }
            let total = used.iter().filter(|&&present| present).count();
            self.pitch_count = total.min(if part == Part::Bass { 7 } else { 10 });
            let mut row = 0;
            for (rank, pitch) in (0..128u8)
                .rev()
                .filter(|&n| used[usize::from(n)])
                .enumerate()
            {
                if rank * self.pitch_count / total == row {
                    self.pitches[row] = pitch;
                    row += 1;
                }
            }
        }
        let mut edited = Step::EMPTY;
        let mut suppressed = Suppressed::EMPTY;
        let mut held = [None; 4];
        let mut events = clip.events.iter().peekable();
        let mut lanes = [255; 3];
        let mut slide = false;
        let start = u16::from(at.bar) * BAR;
        for tick in 0..start + BAR {
            let t = usize::from(tick % BAR);
            let step = t / 8;
            let phase = tick % 8;
            if phase == 0 {
                let from_factory = !edited.edited();
                let tied = edited.tied();
                edited = EDITS.playing_step(
                    Address {
                        bar: (tick / BAR) as u8,
                        step: step as u8,
                        ..at
                    },
                    guitar_mode,
                );
                if (edited.edited() || tied) && !part.is_kit() {
                    if from_factory {
                        for &n in held.iter().flatten() {
                            suppressed.cut(n);
                        }
                    }
                    held.fill(None);
                }
            }
            let mut apply = |msg| match msg {
                MidiMessage::On(n) if part.is_kit() => {
                    if tick >= start
                        && let Some(voice) = part.drum(n.number)
                        && let Some(row) = part.pads().iter().position(|&v| v == voice)
                    {
                        self.cells[row][step].gate = 255;
                        self.cells[row][step].accent |= n.velocity >= 100;
                    }
                }
                MidiMessage::On(n) => {
                    let row = self.pitch_row(n.number);
                    if tick >= start {
                        let cell = &mut self.cells[row][step];
                        cell.accent |= n.velocity >= 100;
                        cell.slide |= edited.slide().unwrap_or(slide)
                            || (!poly && held.iter().any(Option::is_some));
                    }
                    if poly {
                        if !held.contains(&Some(n.number))
                            && let Some(v) = held.iter_mut().find(|v| v.is_none())
                        {
                            *v = Some(n.number);
                        }
                    } else {
                        held[0] = Some(n.number);
                    }
                }
                MidiMessage::Off(n) => {
                    if let Some(v) = held.iter_mut().find(|v| **v == Some(n)) {
                        *v = None;
                    }
                }
                MidiMessage::Control(CC_SLIDE, value) => slide = value >= 64,
                MidiMessage::Control(cc, value) => {
                    if let Some(lane) = [74, 71, 17].iter().position(|&n| n == cc) {
                        lanes[lane] = value;
                    }
                }
            };
            while let Some(e) = events.next_if(|e| e.tick() == tick) {
                let msg = e.message();
                if suppressed.factory(edited, part, msg, phase) {
                    apply(msg);
                }
            }
            for msg in crate::sequencer::edit::events(&edited, phase) {
                apply(msg);
            }
            if tick >= start {
                self.curves[t] = lanes;
                for &n in held.iter().flatten() {
                    let row = self.pitch_row(n);
                    self.cells[row][step].gate |= 1 << (t % 8);
                }
            }
        }
    }

    fn drum_pixel(
        &self,
        (part, theme): (Part, &PanelColors),
        step: usize,
        x: usize,
        y: usize,
        head: bool,
        enabled: bool,
    ) -> Rgb565 {
        // Six voice lanes share a separate row of transport lamps.
        let row_h = DRUM_ROW_HEIGHT;
        let row = y / row_h;
        let dy = y % row_h;
        if row >= part.pads().len() {
            if (140..146).contains(&y) && (2..10).contains(&x) {
                return rgb565(if head && (141..145).contains(&y) && (3..9).contains(&x) {
                    palette::rack::LIVE
                } else {
                    palette::rack::PLATE
                });
            }
            if (151..154).contains(&y) && step.is_multiple_of(4) {
                return theme.accent;
            }
            return theme.face;
        }
        if x < 2 && step.is_multiple_of(4) {
            return theme.muted;
        }
        if !(2..11).contains(&x) || !(3..row_h - 3).contains(&dy) {
            return theme.face;
        }
        // The colored caps identify groups of four. The inset lens carries the hit.
        let eight = part == Part::Tr808;
        if !(3..10).contains(&x) || !(7..15).contains(&dy) {
            return if eight {
                drums::STEP_COLORS_808[step / 4]
            } else {
                rgb565(palette::TR909.keys[(step / 4) % 2])
            };
        }
        let cell = self.cells[row][step];
        let on = cell.gate != 0;
        if on && !enabled {
            // A hit outside the loop can still be edited. Keep its lens
            // distinct from an empty step, including on a muted track.
            return theme.muted;
        }
        let lens = if eight {
            match (on, head, cell.accent) {
                (false, _, _) => palette::drums::OFF_808,
                (true, true, _) => palette::drums::STRIKE_808,
                (true, false, true) => palette::drums::ACCENT_808,
                (true, false, false) => palette::drums::ON_808,
            }
        } else {
            let (lens, core) = if !on {
                palette::drums::OFF_909
            } else if head {
                palette::drums::STRIKE_909
            } else {
                palette::drums::ON_909
            };
            // A second row of light marks a programmed accent at this scale.
            if dy == 9 || (dy == 10 && cell.accent && on) {
                core
            } else {
                lens
            }
        };
        rgb565(lens)
    }

    fn pixel(
        &self,
        (part, theme): (Part, &PanelColors),
        rows: usize,
        step: usize,
        x: usize,
        y: usize,
        head: bool,
        enabled: bool,
    ) -> Rgb565 {
        if part.is_kit() {
            return self.drum_pixel((part, theme), step, x, y, head, enabled);
        }
        let row = y / 16;
        let dy = y % 16;
        let background = if head { theme.surface } else { theme.face };
        if row < rows {
            let c = self.cells[row][step];
            if part == Part::Bass && (1..=5).contains(&dy) {
                let flag = if c.accent && (1..=3).contains(&x) {
                    Some(([2, 5, 7, 5, 5], x - 1))
                } else if c.slide && (7..=9).contains(&x) {
                    Some(([3, 4, 2, 1, 6], x - 7))
                } else {
                    None
                };
                if flag.is_some_and(|(glyph, dx)| glyph[dy - 1] & (4 >> dx) != 0) {
                    return if enabled { theme.ink } else { theme.muted };
                }
            }
            if (7..=12).contains(&dy) && (c.gate & (1 << (x * 8 / WIDTH))) != 0 {
                return if !enabled {
                    theme.muted
                } else if head {
                    theme.ink
                } else {
                    if part == Part::Bass && c.accent {
                        theme.ink
                    } else {
                        theme.accent
                    }
                };
            }
        } else if part == Part::Bass && row < rows + 3 {
            let lane = row - rows;
            let t = step * 8 + x * 8 / WIDTH;
            let v = self.curves[t][lane];
            if v < 128 {
                let height = |v: u8| 14 - usize::from(v) * 12 / 127;
                let a = height(v);
                let b = self.curves[t.saturating_sub(1)][lane];
                let b = if b < 128 { height(b) } else { a };
                if (a.min(b)..=a.max(b)).contains(&dy) {
                    return if enabled {
                        ACID_LANES[lane]
                    } else {
                        theme.muted
                    };
                }
            }
        } else {
            return background;
        }
        if x == 0 || dy == 15 {
            if step.is_multiple_of(4) {
                theme.muted
            } else {
                theme.surface
            }
        } else {
            background
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct BankButton {
    selected: bool,
    queued: bool,
    dark: bool,
}

pub(super) struct Grid {
    previous: Option<(crate::panel::Channel, Slot, u8, bool, u32, bool, GuitarMode)>,
    cursor: Option<u8>,
    drum_row: Option<Voice>,
    buttons: [Option<BankButton>; SLOTS],
    head: Option<u8>,
    roll: Roll,
}

impl Grid {
    pub(super) const fn new() -> Self {
        Self {
            previous: None,
            cursor: None,
            drum_row: None,
            buttons: [None; SLOTS],
            head: None,
            roll: Roll {
                pitches: [0; 10],
                pitch_count: 0,
                cells: [[Cell {
                    gate: 0,
                    accent: false,
                    slide: false,
                }; 16]; 10],
                curves: [[255; 3]; 128],
            },
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.previous = None;
        self.cursor = None;
        self.drum_row = None;
        self.buttons = [None; SLOTS];
        self.head = None;
    }

    async fn labels(
        &self,
        lcd: &mut AsyncDisplay<'_, Clock>,
        strip: &mut [[u8; 2]],
        (part, theme): (Part, &PanelColors),
        drum_row: Option<Voice>,
        reset: bool,
    ) -> Result<(), Error> {
        let rows = self.roll.rows(part);
        let paper = theme.face;
        if reset {
            for y in (0..HEIGHT).step_by(16) {
                let mut band = Band::new(strip, 0, 0, LEFT as u16, 16, paper)
                    .with_panel_type(super::lettering::panel_type(part));
                if !part.is_kit() {
                    let row = y / 16;
                    if row < rows {
                        let n = self.roll.pitches[row];
                        let name = note_name(n);
                        band.label(
                            core::str::from_utf8(&name)
                                .expect("ASCII note")
                                .trim_ascii_end(),
                            Point::new(4, 4),
                            Alignment::Left,
                            theme.ink,
                        );
                    } else if part == Part::Bass && row < rows + 3 {
                        band.label(
                            ["CUT", "RES", "DRV"][row - rows],
                            Point::new(4, 4),
                            Alignment::Left,
                            ACID_LANES[row - rows],
                        );
                    }
                }
                lcd.write_rect_buffered(
                    0,
                    (TOP + y) as u16,
                    LEFT as u16,
                    16,
                    band.pixels.as_flattened(),
                )
                .await?;
            }
        }
        if part.is_kit() {
            let h = DRUM_ROW_HEIGHT;
            for (i, v) in part.pads().iter().enumerate() {
                let voice = Some(*v);
                if !reset && voice != self.drum_row && voice != drum_row {
                    continue;
                }
                let (fill, ink) = if voice == drum_row {
                    (theme.selected.fill, theme.selected.ink)
                } else {
                    (paper, theme.ink)
                };
                let mut band = Band::new(strip, 0, 0, LEFT as u16, 12, fill)
                    .with_panel_type(super::lettering::panel_type(part));
                band.label(drum_label(part, *v), Point::new(4, 1), Alignment::Left, ink);
                lcd.write_rect_buffered(
                    0,
                    (TOP + i * h + (h - 12) / 2) as u16,
                    LEFT as u16,
                    12,
                    band.pixels.as_flattened(),
                )
                .await?;
            }
        }
        Ok(())
    }

    async fn buttons(
        &mut self,
        lcd: &mut AsyncDisplay<'_, Clock>,
        strip: &mut [[u8; 2]],
        (part, theme): (Part, &PanelColors),
        active: Slot,
        next: Slot,
        pressed_off: bool,
    ) -> Result<(), Error> {
        const LABELS: [&str; SLOTS] = [
            "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
        ];
        const WIDTH: u16 = 240 / SLOTS as u16;
        for (i, label) in LABELS.into_iter().enumerate() {
            let number = i as u8 + 1;
            let requested = number == next.number();
            let state = BankButton {
                selected: number == active.number(),
                queued: requested && next != active,
                dark: requested && pressed_off,
            };
            if self.buttons[i] == Some(state) {
                continue;
            }
            let mut button = Band::new(strip, 0, 0, WIDTH, 16, theme.face)
                .with_panel_type(super::lettering::panel_type(part));
            if !state.dark {
                let row = theme.row(state.selected);
                button.rect(
                    Point::new(1, 2),
                    Size::new(u32::from(WIDTH - 2), 14),
                    row.fill,
                );
                button.label(
                    label,
                    Point::new(i32::from(WIDTH / 2), 4),
                    Alignment::Center,
                    row.ink,
                );
            }
            if state.queued {
                button.rect(
                    Point::new(2, 14),
                    Size::new(u32::from(WIDTH - 6), 2),
                    theme.accent,
                );
            }
            lcd.write_rect_buffered(
                i as u16 * WIDTH,
                208,
                WIDTH,
                16,
                button.pixels.as_flattened(),
            )
            .await?;
            self.buttons[i] = Some(state);
        }
        Ok(())
    }

    /// Stack up to four miniature piano rolls or kit grids on the generator page.
    pub(super) async fn preview(
        &mut self,
        lcd: &mut Display,
        clock: &mut Clock,
        strip: &mut [[u8; 2]],
        labels: &super::Labels,
        theme: &PanelColors,
    ) -> Result<(), Error> {
        const X: u16 = 24;
        const W: u16 = 208;
        let seq = &labels.seq;
        let part = labels.focus;
        let slot = seq.slot(seq.channel, part);
        let house_m7 = part.uses_house_patterns(labels.voice.waveform, labels.mode);
        let clip = slot.factory_clip(part, seq.channel, house_m7);
        let mut lcd = lcd.as_async(clock)?;
        for bar in 0..4 {
            if bar < clip.bars {
                self.roll.read(
                    &clip,
                    Address {
                        house_m7,
                        channel: seq.channel,
                        part,
                        slot,
                        bar,
                        step: 0,
                    },
                    labels.guitar_mode,
                );
            }
            let rows = self.roll.rows(part);
            for y in [0_u16, 8] {
                let mut band = Band::new(strip, 0, y, W, 8, theme.face);
                if bar < clip.bars {
                    for step in 0..16 {
                        let x = (step * 13 + usize::from(step % 4 == 0) * 2) as i32;
                        band.rect(Point::new(x, 1), Size::new(11, 14), theme.surface);
                        for row in 0..rows {
                            let cell = self.roll.cells[row][step];
                            if cell.gate != 0 {
                                let y = 2 + row * 11 / rows.saturating_sub(1).max(1);
                                let ink = if cell.accent { theme.accent } else { theme.ink };
                                band.rect(Point::new(x + 1, y as i32), Size::new(9, 2), ink);
                            }
                        }
                    }
                }
                lcd.write_rect_buffered(
                    X,
                    128 + u16::from(bar) * 16 + y,
                    W,
                    8,
                    band.pixels.as_flattened(),
                )
                .await?;
            }
        }
        lcd.flush().await
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "The grid borrows the shared panel drawing buffers."
    )]
    pub(super) async fn paint(
        &mut self,
        lcd: &mut Display,
        clock: &mut Clock,
        text: &mut TextGrid,
        strip: &mut [[u8; 2]],
        (labels, theme): (&super::Labels, &PanelColors),
        position: Option<Position>,
        bank: BankPosition,
    ) -> Result<(), Error> {
        let (seq, part) = (labels.seq, labels.focus);
        let next = seq.slot(seq.channel, part);
        let position = position.filter(|_| seq.transport.playing());
        let editing = seq.page == Some(SeqPage::Step);
        let phrase = editing && part == Part::Bass && seq.entry.active();
        let drum_row = seq.drum_row(part);
        let cursor = editing.then_some(seq.cursor);
        let follow = position.filter(|_| !editing);
        let slot = follow.map_or(next, |_| bank.slot);
        let house_m7 = follow.map_or_else(
            || part.uses_house_patterns(labels.voice.waveform, labels.mode),
            |_| bank.house_m7,
        );
        let clip = slot.factory_clip(part, seq.channel, house_m7);
        let bar = follow.map_or(seq.bar % clip.bars, |_| bank.bar % clip.bars);
        let head = position
            .filter(|_| bank.slot == slot && bank.house_m7 == house_m7 && bank.bar == bar)
            .map(|_| bank.step);
        let length = EDITS.loop_steps(part, seq.channel, slot, house_m7);
        let active_steps = length.saturating_sub(bar * 16);
        let enabled = seq.enabled[seq.channel.index()];
        let key = (
            seq.channel,
            slot,
            bar,
            enabled,
            seq.edit_revision,
            house_m7,
            labels.guitar_mode,
        );
        let changed = self.previous != Some(key);
        let mut lcd = lcd.as_async(clock)?;
        if seq.page == Some(SeqPage::Pattern) {
            // K4 belongs to the requested slot. Until launch the roll still
            // shows the sounding slot, with its own loop boundary.
            let selected_house = part.uses_house_patterns(labels.voice.waveform, labels.mode);
            let requested = EDITS.loop_steps(part, seq.channel, next, selected_house);
            text.text(0, 2, b"L", theme.muted);
            text.number(1, 2, 2, u32::from(requested), theme.accent);
            self.buttons(
                &mut lcd,
                strip,
                (part, theme),
                slot,
                next,
                seq.pressed_key_dark,
            )
            .await?;
        } else if editing {
            // The margin beside the beat numbers leaves both footer lines
            // available for the controls, including while edits are unsaved.
            if drum_row.is_none() {
                text.text(0, 2, b"P", theme.ink);
                text.number(1, 2, 2, u32::from(slot.number()), theme.ink);
            }
            if part.is_kit() {
                if drum_row.is_some() {
                    text.text(0, 13, b"K3 ROT   HOLD+K3 VEL", theme.ink);
                    text.text(0, 2, b"V", theme.ink);
                    if let Some(velocity) = seq.drum_level(&EDITS, part) {
                        text.number(1, 2, 3, u32::from(velocity), theme.ink);
                    } else {
                        text.text(1, 2, b" --", theme.ink);
                    }
                } else {
                    text.text(0, 13, b"WHITE 1-6   K4<STEP ", theme.ink);
                }
            } else if part == Part::Bass {
                let value = if phrase {
                    text.text(0, 13, b"K3 ROT ", theme.ink);
                    text.text(9, 13, b"  LENGTH ", theme.ink);
                    seq.entry.rotation
                } else {
                    text.text(0, 13, b"K3 ADV ", theme.ink);
                    text.text(9, 13, b"  K4 LEN ", theme.ink);
                    seq.entry.stride
                };
                text.number(7, 13, 2, u32::from(value), theme.accent);
                text.number(18, 13, 2, u32::from(seq.entry.width), theme.accent);
            } else {
                text.text(0, 13, b"K1 STEP K2 BAR K3+", theme.ink);
                text.number(18, 13, 2, u32::from(seq.entry.stride), theme.ink);
            }
            let dirty = seq.save == SaveStatus::Changed;
            text.text(19, 2, if dirty { b"*" } else { b" " }, theme.ink);
        } else {
            text.text(0, 13, b"P", theme.ink);
            text.number(1, 13, 2, u32::from(slot.number()), theme.ink);
            text.text(4, 13, b"PLAY TO OVERDUB ", theme.ink);
        }
        text.number(16, 0, 1, u32::from(bar) + 1, theme.ink);
        text.text(17, 0, [b'/', b'0' + clip.bars], theme.ink);
        if let Some(head) = cursor.or(head) {
            text.number(17, 1, 2, u32::from(head) + 1, theme.ink);
        } else {
            text.text(17, 1, b"--", theme.ink);
        }
        if seq.page == Some(SeqPage::Pattern) && seq.full {
            text.text(0, 14, b"NO ROOM FOR THIS BAR", theme.ink);
        } else if seq.full && matches!(seq.page, Some(SeqPage::Record | SeqPage::Step)) {
            text.text(0, 14, b"EDIT LIMIT REACHED  ", theme.ink);
        } else if seq.page == Some(SeqPage::Pattern)
            && matches!(seq.save, SaveStatus::Clean | SaveStatus::Changed)
        {
            if slot != next {
                text.text(0, 14, b"QUEUED    NEXT BAR  ", theme.ink);
                text.number(7, 14, 2, u32::from(next.number()), theme.ink);
            } else if seq.can_return(part, house_m7) {
                text.text(
                    0,
                    14,
                    if seq.transport.playing() {
                        b"1 NEW 2 DUP 3 BACK  "
                    } else {
                        b"1 NEW 2 DUP 3 UNDO  "
                    },
                    theme.ink,
                );
            } else {
                text.text(0, 14, b"K4 LEN   1NEW 2DUP  ", theme.ink);
            }
            if seq.save == SaveStatus::Changed {
                text.text(19, 14, b"*", theme.ink);
            }
        } else if editing
            && part == Part::Bass
            && seq.save != SaveStatus::Saving
            && let Some(message) = seq.entry.message()
        {
            text.text(0, 14, message.as_bytes(), theme.ink);
        } else if editing && matches!(seq.save, SaveStatus::Clean | SaveStatus::Changed) {
            let hint = if drum_row.is_some() {
                "SELECT DRUM  K4>PADS"
            } else if part.is_kit() {
                "K1 STEP  K2 BAR     "
            } else if phrase {
                "KEY SET SELECT< STEP"
            } else if part != Part::Bass {
                "KEY SET  SEL+KEY DEL"
            } else if seq.entry.can_undo() {
                "SEL+SELECT< UNDO BAR"
            } else {
                "SELECT> COPY PHRASE "
            };
            text.text(0, 14, hint.as_bytes(), theme.ink);
        } else if !seq.save.label().is_empty() {
            text.text(0, 14, seq.save.label().as_bytes(), theme.ink);
        } else if seq.page == Some(SeqPage::Record) {
            text.text(0, 14, b"REC AGAIN TO FINISH ", theme.ink);
        } else {
            text.text(0, 14, b"HOLD EDIT: GENERATE ", theme.ink);
        }
        if !changed && head == self.head && cursor == self.cursor && drum_row == self.drum_row {
            return lcd.flush().await;
        }
        let mut reset_labels = self.previous.is_none();
        if changed {
            let old_labels = (self.roll.pitch_count, self.roll.pitches);
            self.roll.read(
                &clip,
                Address {
                    house_m7,
                    channel: seq.channel,
                    part,
                    slot,
                    bar,
                    step: 0,
                },
                labels.guitar_mode,
            );
            reset_labels |= old_labels != (self.roll.pitch_count, self.roll.pitches);
        }
        if reset_labels || drum_row != self.drum_row {
            self.labels(&mut lcd, strip, (part, theme), drum_row, reset_labels)
                .await?;
        }
        let rows = self.roll.rows(part);
        // One outline encloses the destination, leaving the running head
        // visible inside. A mode or length change invalidates the grid.
        // A cursor move alone must repaint both spans, even if they overlap.
        let span = if phrase { seq.entry.width } else { 1 };
        for step in 0..16u8 {
            let covers =
                |pos: Option<u8>| pos.is_some_and(|first| (first..first + span).contains(&step));
            let selected = covers(cursor);
            if !changed
                && !(head != self.head && [self.head, head].contains(&Some(step)))
                && !(cursor != self.cursor && (selected || covers(self.cursor)))
            {
                continue;
            }
            let left = cursor == Some(step);
            let right = cursor.is_some_and(|first| first + span == step + 1);
            for top in [0, HALF] {
                let pixels = &mut strip[..WIDTH * HALF];
                for y in top..top + HALF {
                    for x in 0..WIDTH {
                        pixels[(y - top) * WIDTH + x] = if selected
                            && ((left && x == 0)
                                || (right && x == WIDTH - 1)
                                || y == 0
                                || y == HEIGHT - 1)
                        {
                            theme.selected.fill
                        } else {
                            self.roll.pixel(
                                (part, theme),
                                rows,
                                usize::from(step),
                                x,
                                y,
                                head == Some(step),
                                enabled && step < active_steps,
                            )
                        }
                        .to_be_bytes();
                    }
                }
                lcd.write_rect_buffered(
                    (LEFT + usize::from(step) * WIDTH) as u16,
                    (TOP + top) as u16,
                    WIDTH as u16,
                    HALF as u16,
                    pixels.as_flattened(),
                )
                .await?;
            }
        }
        lcd.flush().await?;
        self.previous = Some(key);
        self.head = head;
        self.cursor = cursor;
        self.drum_row = drum_row;
        Ok(())
    }
}

pub(super) fn generator(text: &mut TextGrid, labels: &super::Labels, theme: &PanelColors) {
    use crate::sequencer::generate::Mode;

    let seq = &labels.seq;
    let part = labels.focus;
    let slot = seq.slot(seq.channel, part);
    let clip = slot.factory_clip(
        part,
        seq.channel,
        part.uses_house_patterns(labels.voice.waveform, labels.mode),
    );
    let options = seq.generator;
    let ink = theme.ink;
    text.text(0, 3, "GENERATE", ink);
    text.text(11, 3, "PATTERN", theme.muted);
    text.number(18, 3, 2, u32::from(slot.number()), ink);
    let pitched = options.pitched(part);
    for (row, label, value) in [
        (4, "1 MODE", options.mode.name(part)),
        (5, "2 KEY", if pitched { options.root_name() } else { "-" }),
        (
            6,
            "3 SCALE",
            if pitched { options.scale_name() } else { "-" },
        ),
    ] {
        text.text(0, row, label, theme.muted);
        let mut field = [b' '; 11];
        field[..value.len()].copy_from_slice(value.as_bytes());
        text.text(9, row, field, ink);
    }
    text.text(0, 7, "4 DENSITY", theme.muted);
    if options.mode == Mode::Rhythm {
        text.text(10, 7, "KEEP", ink);
    } else {
        text.number(10, 7, 3, u32::from(options.density), ink);
        text.text(13, 7, "%", ink);
    }
    for bar in 0..4 {
        let label = if bar < clip.bars { b'1' + bar } else { b' ' };
        text.text(0, 8 + usize::from(bar), [label], theme.muted);
    }
    text.text(
        0,
        12,
        if seq.full {
            "EDIT LIMIT REACHED  "
        } else if seq.preview_bars != 0 && seq.preview_dirty {
            "ROLL FOR NEW SETUP  "
        } else if seq.preview_bars != 0 {
            "PREVIEW             "
        } else {
            "CURRENT PATTERN     "
        },
        ink,
    );
    text.text(
        0,
        13,
        if seq.preview_bars != 0 {
            "SEL ROLL   EDIT KEEP"
        } else {
            "SEL ROLL            "
        },
        ink,
    );
    text.text(0, 14, "HOME CANCEL", theme.muted);
}

fn note_name(note: u8) -> [u8; 4] {
    const NAMES: [&[u8; 2]; 12] = [
        b"C ", b"C#", b"D ", b"D#", b"E ", b"F ", b"F#", b"G ", b"G#", b"A ", b"A#", b"B ",
    ];
    let [letter, accidental] = *NAMES[usize::from(note % 12)];
    let octave = if note < 12 {
        *b"-1"
    } else {
        [b'0' + note / 12 - 1, b' ']
    };
    if accidental == b' ' {
        [letter, octave[0], octave[1], b' ']
    } else {
        [letter, accidental, octave[0], octave[1]]
    }
}

pub(super) async fn tempo(
    lcd: &mut super::PanelDisplay<'_>,
    pixels: &mut [[u8; 2]],
    bpm: u16,
    theme: &PanelColors,
) -> Result<(), Error> {
    use wavegraph_ui::{Dial, DialColors, Paint, dial_pointer, embedded::Embedded};
    let dial = Dial {
        center: wavegraph_ui::Point::new(83, 115),
        scale: 2,
        pointer: dial_pointer(((bpm.saturating_sub(30) * 127) / 270) as u8, 127),
        colors: DialColors {
            shadow: theme.face,
            skirt: theme.muted,
            bevel: theme.muted,
            cap: theme.surface,
            tick: theme.ink,
            pointer: theme.accent,
        },
    };
    let reading = panel_format!(8; "{bpm} BPM").expect("tempo");
    for y in (80..152).step_by(super::BAND) {
        let mut band = Band::new(pixels, 32, y, 176, 8, theme.surface);
        dial.paint(&mut Embedded::new(&mut band))
            .expect("infallible strip");
        band.label(
            "MASTER TEMPO",
            Point::new(121, 91),
            Alignment::Left,
            theme.muted,
        );
        band.title(&reading, Point::new(121, 109), theme.ink);
        band.label(
            "KNOB 3",
            Point::new(121, 129),
            Alignment::Left,
            theme.accent,
        );
        lcd.write_rect(32, y, 176, 8, band.pixels).await?;
    }
    lcd.flush().await
}
