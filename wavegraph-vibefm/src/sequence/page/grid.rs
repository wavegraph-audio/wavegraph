//! A bar of pitched notes or six synchronized drum lanes. The bar tabs and
//! the playhead have their own strips outside the touchable key faces, so
//! advancing the transport never has to restore a glyph or an edit marker.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "All positions are inside a 480 x 320 display, with four bars of sixteen steps."
)]

mod chord;
use super::{BAR, Cell, Instrument, PatternPage, Tool};
use crate::panel::{Frame, drums::voice_label, ink, note_name, scheme};
use core::fmt::Write as _;
use heapless::String;
use wavegraph_patterns::SLOT_NAMES;
use wavegraph_ui::{
    Point, Rect,
    embedded::rgb565,
    embedded_graphics::prelude::Point as Pixel,
    lettering::{AsciiFont, GRID, HEADING, LEGEND},
    palette::{self, rack},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Hit {
    Record,
    Bar(u8),
    Step { step: u8, voice: Option<usize> },
    Note(usize),
    RemoveNote,
    Voice(usize),
    Tool(Tool),
}

const QUEUE: Rect = rect(160, 35, 51, 24);
const RECORD: Rect = rect(279, 35, 36, 23);

const fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
    Rect {
        origin: Point::new(x, y),
        width,
        height,
    }
}

fn tab(bar: u8) -> Rect {
    rect(320 + 40 * i32::from(bar), 34, 37, 24)
}

fn bass_key(step: u8) -> Rect {
    rect(
        4 + 119 * i32::from(step % 4),
        96 + 46 * i32::from(step / 4),
        115,
        41,
    )
}

fn lane(voice: usize) -> Rect {
    rect(
        3,
        110 + 28 * i32::try_from(voice).expect("six drum lanes"),
        55,
        24,
    )
}

fn drum_key(step: u8, voice: usize) -> Rect {
    // Four steps take 104 pixels. Leave a wider gap at the downbeat of
    // each group so a row of identical hits still reads as four beats.
    let width = if step % 4 == 3 { 22 } else { 24 };
    rect(62 + 26 * i32::from(step), lane(voice).origin.y, width, 24)
}

pub(crate) fn tools(model: usize) -> &'static [Tool] {
    use Tool::*;
    if model < 2 {
        &[
            Mark, Copy, Paste, Ramp, Accent, Slide, Restore, Clear, Undo, Duplicate, New, Reset,
        ]
    } else {
        &[
            Mark, Copy, Paste, Ramp, Restore, Clear, Duplicate, Undo, New, Reset,
        ]
    }
}

fn quick(model: usize) -> [Tool; 4] {
    use Tool::*;
    if model < 2 {
        [Accent, Slide, Mark, Undo]
    } else {
        [Mark, Copy, Paste, Undo]
    }
}

/// Both the encoder order and the touch map follow the painted buttons.
fn buttons(model: usize, expanded: bool) -> impl Iterator<Item = (Tool, Rect)> {
    let compact = quick(model);
    let menu = tools(model);
    let count = if expanded { menu.len() } else { compact.len() };
    (0..count).map(move |index| {
        let i = i32::try_from(index).expect("twelve tools");
        if !expanded {
            (compact[index], rect(192 + i * 72, 65, 69, 26))
        } else if model < 2 {
            (menu[index], rect(4 + i % 3 * 159, 96 + i / 3 * 46, 154, 42))
        } else {
            (menu[index], rect(4 + i % 2 * 238, 96 + i / 2 * 37, 234, 33))
        }
    })
}

impl PatternPage {
    pub(crate) fn hit(&self, ch: usize, x: i32, y: i32) -> Option<Hit> {
        let point = Point::new(x, y);
        if RECORD.contains(point) {
            return Some(Hit::Record);
        }
        if let Some(bar) = (0..self.bars(ch)).find(|&i| tab(i).contains(point)) {
            return Some(Hit::Bar(bar));
        }
        if let Some((tool, _)) =
            buttons(self.model(ch), self.tools).find(|(_, key)| key.contains(point))
        {
            return Some(Hit::Tool(tool));
        }
        if self.tools {
            return None;
        }
        if self.editing_notes() {
            return self.chord_hit(ch, point);
        }
        if self.instrument(ch).is_melodic() {
            return (0..BAR)
                .find(|&i| bass_key(i).contains(point))
                .map(|step| Hit::Step { step, voice: None });
        }
        for voice in 0..6 {
            if lane(voice).contains(point) {
                return Some(Hit::Voice(voice));
            }
            if let Some(step) = (0..BAR).find(|&i| drum_key(i, voice).contains(point)) {
                return Some(Hit::Step {
                    step,
                    voice: Some(voice),
                });
            }
        }
        None
    }
}

fn fill(frame: &mut Frame<'_>, area: Rect, color: u32) {
    frame.rect(
        area.origin.x,
        area.origin.y,
        area.width,
        area.height,
        rgb565(color),
    );
}

fn label(frame: &mut Frame<'_>, area: Rect, value: &str, font: AsciiFont<'_>, bg: u32, fg: u32) {
    let center = area.center();
    let x = center.x - i32::try_from(value.len() * font.width() / 2).expect("panel label");
    let y = center.y - i32::try_from(font.height() / 2).expect("panel font");
    frame.text(
        Pixel::new(x, y),
        value,
        font,
        1,
        ink(rgb565(bg), rgb565(fg)),
    );
}

fn digits(value: u8) -> String<3> {
    let mut text = String::new();
    write!(text, "{value:02}").expect("MIDI byte");
    text
}

fn cursor(frame: &mut Frame<'_>, area: Rect) {
    let Point { x, y } = area.origin;
    fill(
        frame,
        rect(x - 1, y - 1, area.width + 2, area.height + 2),
        rack::LEVEL,
    );
}

fn bass_pad(
    frame: &mut Frame<'_>,
    instrument: Instrument,
    step: u8,
    note: Option<Cell>,
    focused: bool,
) {
    let key = bass_key(step);
    let Point { x, y } = key.origin;
    if focused {
        cursor(frame, key);
    }
    let (bg, fg) = if note.is_none() {
        (rack::PLATE, rack::MUTED)
    } else if instrument == Instrument::Mono {
        (scheme(instrument).scope_peak, rack::INK)
    } else if instrument.is_polyphonic() {
        (
            if focused {
                rack::LEVEL
            } else {
                chord::color(instrument)
            },
            rack::INK,
        )
    } else {
        (palette::TB303.body, palette::TB303.ink)
    };
    fill(frame, key, bg);
    label(
        frame,
        rect(x + 3, y + 3, 22, 16),
        &digits(step + 1),
        HEADING,
        bg,
        fg,
    );
    if focused {
        fill(frame, rect(x, y, 3, key.height), rack::LEVEL);
    }
    let Some(cell) = note else {
        label(frame, key, "REST", LEGEND, bg, rack::MUTED);
        return;
    };
    let mut buf = [0; 4];
    let pitch = note_name(Some(cell.note.number), &mut buf);
    label(frame, rect(x + 26, y + 3, 48, 18), pitch, GRID, bg, fg);
    let mut values = String::<12>::new();
    let tied = cell.slide && instrument.is_polyphonic();
    if tied {
        write!(values, "V{:03}  TIE", cell.note.velocity).expect("velocity and tie");
    } else {
        write!(values, "V{:03}  G{}/8", cell.note.velocity, cell.gate).expect("velocity and gate");
    }
    label(frame, rect(x + 4, y + 22, 70, 16), &values, LEGEND, bg, fg);
    if cell.len() > 1 {
        let count = rect(x + 77, y + 4, 34, 15);
        let mut text = String::<2>::new();
        write!(text, "+{}", cell.len() - 1).expect("five additional voices");
        fill(frame, count, rack::INK);
        label(frame, count, &text, HEADING, rack::INK, bg);
    }
    if cell.note.velocity >= 100 {
        let offset = if instrument.is_polyphonic() { 22 } else { 4 };
        let tag = rect(x + 77, y + offset, 34, 15);
        fill(frame, tag, palette::bass::OXIDE);
        label(frame, tag, "ACC", LEGEND, palette::bass::OXIDE, rack::TEXT);
    }
    if cell.slide && !tied {
        label(
            frame,
            rect(x + 77, y + 22, 34, 16),
            "SLIDE",
            LEGEND,
            bg,
            palette::bass::OXIDE,
        );
    }
}

fn drum_pad(
    frame: &mut Frame<'_>,
    model: usize,
    step: u8,
    voice: usize,
    hit: Option<Cell>,
    focused: bool,
) {
    let key = drum_key(step, voice);
    let Point { x, y } = key.origin;
    if focused {
        cursor(frame, key);
    }
    let Some(cell) = hit else {
        let bg = if step.is_multiple_of(4) {
            rack::SELECTED_PLATE
        } else {
            rack::PLATE
        };
        fill(frame, key, bg);
        fill(frame, rect(key.center().x - 2, y + 11, 4, 2), rack::EDGE);
        return;
    };
    let cap = if model == 2 {
        palette::TR808_KEYS[usize::from(step / 4)]
    } else {
        palette::TR909.body
    };
    fill(frame, key, cap);
    let velocity = cell.note.velocity;
    label(
        frame,
        rect(x, y + 1, key.width, 17),
        &digits(velocity),
        LEGEND,
        cap,
        rack::INK,
    );
    // Velocity zero is a rest. Even the quietest programmed strike gets
    // one pixel, and 127 fills the entire recessed rail.
    let width = key.width - 4;
    fill(frame, rect(x + 2, y + 18, width, 4), rack::INK);
    let length = (u32::from(velocity) * (width - 2)).div_ceil(127);
    let lamp = if model == 2 {
        palette::drums::STRIKE_808
    } else {
        palette::drums::STRIKE_909.0
    };
    fill(frame, rect(x + 3, y + 19, length, 2), lamp);
}

fn caption(tool: Tool, polyphonic: bool) -> (&'static str, &'static str) {
    match tool {
        Tool::Mark => ("MARK", "Start or clear range"),
        Tool::Copy => ("COPY", "Range or whole lane"),
        Tool::Paste => ("PASTE", "Fill gaps at cursor"),
        Tool::Ramp => ("RAMP", "Interpolate velocity"),
        Tool::Undo => ("UNDO", "Last edit"),
        Tool::Restore => ("RESTORE", "Factory step"),
        Tool::Clear => ("CLEAR", "Range or whole lane"),
        Tool::Slide if polyphonic => ("TIE", "To next step"),
        Tool::Slide => ("SLIDE", "To next note"),
        Tool::Accent => ("ACCENT", "Toggle emphasis"),
        Tool::Duplicate => ("DUPLICATE", "Bar to next bar"),
        Tool::New => ("NEW", "Empty this pattern"),
        Tool::Reset => ("RESET", "Factory pattern"),
    }
}

impl PatternPage {
    fn step_info(&self, frame: &mut Frame<'_>, ch: usize) {
        let current = self.cursor(ch);
        let cell = self.current(ch);
        let mut line = String::<32>::new();
        let mut buf = [0; 4];
        let target = if self.instrument(ch).is_melodic() {
            note_name(Some(self.pitch(ch)), &mut buf)
        } else {
            voice_label(self.model(ch), self.voice(ch))
        };
        write!(line, "{:02}  {target}", current % BAR + 1).expect("step and voice");
        if let Some(cell) = cell {
            write!(line, "  V{:03}", cell.note.velocity).expect("velocity");
            if self.instrument(ch).is_melodic() {
                write!(line, "  G{}/8", cell.gate).expect("gate");
            }
        } else {
            line.push_str("  REST").expect("step legend");
        }
        let back = rgb565(rack::BACK);
        frame.text(
            Pixel::new(5, 64),
            &line,
            HEADING,
            1,
            ink(back, rgb565(rack::TEXT)),
        );
        line.clear();
        if let Some(span) = self.span(ch) {
            write!(
                line,
                "{:02}-{:02}  ",
                span.start() + 1,
                span.start() + span.len()
            )
            .expect("selected range");
        }
        let status = self.status(ch);
        let hint = if !status.is_empty() {
            status
        } else if self.tools {
            "1 SELECT   DATA APPLY"
        } else {
            "SHIFT+TAP SELECT"
        };
        line.push_str(hint).expect("range and status");
        frame.text(
            Pixel::new(5, 79),
            &line,
            LEGEND,
            1,
            ink(back, rgb565(rack::HOT)),
        );
    }

    fn toolbar(&self, frame: &mut Frame<'_>, ch: usize) {
        let instrument = self.instrument(ch);
        let polyphonic = instrument.is_polyphonic();
        if polyphonic && !self.tools {
            self.chord_info(frame, ch);
        } else {
            self.step_info(frame, ch);
        }
        if self.tools {
            label(
                frame,
                rect(186, 65, 290, 25),
                "F5  RETURN TO GRID",
                HEADING,
                rack::BACK,
                rack::LEVEL,
            );
        }
        for (tool, key) in buttons(self.model(ch), self.tools) {
            let lit = match tool {
                Tool::Slide => self.current(ch).is_some_and(|c| c.slide),
                Tool::Accent => self.target_note(ch).is_some_and(|n| n.velocity >= 100),
                Tool::Mark => self.span(ch).is_some(),
                _ => false,
            };
            let available = match tool {
                Tool::Paste => self.can_paste(ch),
                Tool::Undo => self.can_undo(ch),
                _ => true,
            };
            let confirm = self.confirm == Some(tool);
            let focus = self.tools && self.focus == tool;
            let (bg, fg) = if confirm {
                (rack::PEAK, rack::INK)
            } else if lit {
                (
                    if polyphonic {
                        chord::color(instrument)
                    } else {
                        rack::HOT
                    },
                    rack::INK,
                )
            } else if !available {
                (rack::PLATE, rack::MUTED)
            } else {
                (rack::SELECTED_PLATE, rack::TEXT)
            };
            if focus {
                cursor(frame, key);
            }
            fill(frame, key, bg);
            let (title, detail) = caption(tool, polyphonic);
            if self.tools {
                let Point { x, y } = key.origin;
                let heading = rect(x, y + 1, key.width, key.height / 2);
                let detail_box = rect(x, key.center().y, key.width, key.height / 2);
                let title_color = if focus && !confirm && !lit {
                    rack::LEVEL
                } else {
                    fg
                };
                label(frame, heading, title, HEADING, bg, title_color);
                let hint = if confirm {
                    "Press again to confirm"
                } else {
                    detail
                };
                label(
                    frame,
                    detail_box,
                    hint,
                    LEGEND,
                    bg,
                    if confirm || lit { fg } else { rack::MUTED },
                );
            } else {
                label(frame, key, title, HEADING, bg, fg);
            }
        }
    }

    pub(crate) fn draw(&self, frame: &mut Frame<'_>, ch: usize, playhead: Option<u8>) {
        fill(frame, rect(0, 32, 480, 250), rack::BACK);
        let mut name = String::<32>::new();
        for c in SLOT_NAMES[usize::from(self.slot(ch))].chars() {
            name.push(if c.is_ascii() { c } else { '-' })
                .expect("factory name");
        }
        let trace = scheme(self.instrument(ch)).scope.trace;
        frame.text(
            Pixel::new(5, 40),
            &name,
            HEADING,
            1,
            ink(rgb565(rack::BACK), rgb565(trace)),
        );
        let mut swing = String::<9>::new();
        write!(swing, "SHF {}%", self.shuffle.amount()).expect("shuffle percentage");
        label(
            frame,
            rect(214, 35, 62, 24),
            &swing,
            HEADING,
            rack::BACK,
            rack::TEXT,
        );
        self.draw_length(frame, ch, false);
        let rec = RECORD;
        if self.recording {
            fill(frame, rec, rack::PEAK);
            label(frame, rec, "REC", HEADING, rack::PEAK, rack::INK);
        } else {
            fill(frame, rec, rack::PLATE);
            label(frame, rec, "REC", HEADING, rack::PLATE, rack::TEXT);
        }
        let bar = self.cursor(ch) / BAR;
        for i in 0..self.bars(ch) {
            let (bg, fg) = if i == bar {
                (rack::LEVEL, rack::INK)
            } else {
                (rack::PLATE, rack::TEXT)
            };
            fill(frame, tab(i), bg);
            label(
                frame,
                tab(i),
                ["BAR 1", "BAR 2", "BAR 3", "BAR 4"][usize::from(i)],
                LEGEND,
                bg,
                fg,
            );
        }
        self.toolbar(frame, ch);
        if self.editing_notes() {
            self.draw_chord(frame, ch, bar);
        } else if !self.tools {
            self.draw_bar(frame, ch, bar);
        }
        self.draw_playhead(frame, ch, None, playhead);
    }

    fn draw_bar(&self, frame: &mut Frame<'_>, ch: usize, bar: u8) {
        if !self.instrument(ch).is_melodic() {
            for voice in 0..6 {
                let (bg, fg) = if self.voice(ch) == voice {
                    (rack::LEVEL, rack::INK)
                } else {
                    (rack::PLATE, rack::TEXT)
                };
                fill(frame, lane(voice), bg);
                label(
                    frame,
                    lane(voice),
                    voice_label(self.model(ch), voice),
                    HEADING,
                    bg,
                    fg,
                );
            }
        }
        for step in 0..BAR {
            let absolute = bar * BAR + step;
            let marked = self.span(ch).is_some_and(|s| s.indices().contains(&step));
            let current = absolute == self.cursor(ch);
            if self.instrument(ch).is_melodic() {
                bass_pad(
                    frame,
                    self.instrument(ch),
                    step,
                    self.cell(ch, absolute, 0),
                    current,
                );
                if marked {
                    let key = bass_key(step);
                    fill(
                        frame,
                        rect(key.origin.x, key.origin.y, key.width, 2),
                        rack::HOT,
                    );
                }
            } else {
                let key = drum_key(step, 0);
                let area = rect(key.origin.x, 95, key.width, 12);
                let (bg, fg) = if marked {
                    (rack::HOT, rack::INK)
                } else if current {
                    (rack::LEVEL, rack::INK)
                } else {
                    (rack::BACK, rack::MUTED)
                };
                fill(frame, area, bg);
                label(frame, area, &digits(step + 1), LEGEND, bg, fg);
                for voice in 0..6 {
                    drum_pad(
                        frame,
                        self.model(ch),
                        step,
                        voice,
                        self.cell(ch, absolute, voice),
                        current && voice == self.voice(ch),
                    );
                }
            }
        }
    }

    /// One horizontal light below the current bar tab. Put the step
    /// lights in the gutters so an unlit strip always restores plain rack
    /// paint, even beneath the focused cell or an empty, marked step.
    pub(crate) fn draw_playhead(
        &self,
        frame: &mut Frame<'_>,
        ch: usize,
        previous: Option<u8>,
        next: Option<u8>,
    ) {
        if previous == next {
            return;
        }
        for (step, color) in [(previous, rack::BACK), (next, rack::LIVE)] {
            let Some(step) = step.filter(|&s| s < self.bars(ch) * BAR) else {
                continue;
            };
            let bar = step / BAR;
            let light = |frame: &mut Frame<'_>, key: Rect| {
                let y = key.origin.y + i32::try_from(key.height).expect("key height") + 1;
                fill(frame, rect(key.origin.x, y, key.width, 2), color);
            };
            light(frame, tab(bar));
            if !self.tools && bar == self.cursor(ch) / BAR {
                if self.editing_notes() {
                    light(frame, chord::ribbon(step % BAR));
                } else if self.instrument(ch).is_melodic() {
                    light(frame, bass_key(step % BAR));
                } else {
                    for voice in 0..6 {
                        light(frame, drum_key(step % BAR, voice));
                    }
                }
            }
        }
    }

    pub(crate) fn draw_length(&self, frame: &mut Frame<'_>, ch: usize, queued: bool) {
        fill(frame, QUEUE, rack::BACK);
        if queued {
            label(frame, QUEUE, "QUEUED", HEADING, rack::BACK, rack::HOT);
        } else {
            let mut length = String::<6>::new();
            write!(length, "LEN {:02}", self.length(ch)).expect("loop length");
            label(frame, QUEUE, &length, HEADING, rack::BACK, rack::TEXT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        controls::{Controls, Page},
        link::Meters,
        panel::{Display, PIXELS},
        rack::Rack,
        scope::FLAT,
    };

    #[test]
    fn every_pad_and_tool_owns_its_face_but_not_the_gutters() {
        let mut page = PatternPage::default();
        for ch in 0..4 {
            let check = |page: &PatternPage, key: Rect, hit: Hit| {
                let Point { x, y } = key.origin;
                let right = x + i32::try_from(key.width).expect("key width");
                let bottom = y + i32::try_from(key.height).expect("key height");
                assert_eq!(page.hit(ch, x, y), Some(hit));
                assert_eq!(page.hit(ch, right - 1, bottom - 1), Some(hit));
                assert_eq!(page.hit(ch, right, y), None);
                assert_eq!(page.hit(ch, x, bottom), None);
            };
            page.tools = false;
            check(&page, RECORD, Hit::Record);
            for bar in 0..page.bars(ch) {
                check(&page, tab(bar), Hit::Bar(bar));
            }
            if ch < 2 {
                for step in 0..BAR {
                    check(&page, bass_key(step), Hit::Step { step, voice: None });
                }
            } else {
                for voice in 0..6 {
                    check(&page, lane(voice), Hit::Voice(voice));
                    for step in 0..BAR {
                        check(
                            &page,
                            drum_key(step, voice),
                            Hit::Step {
                                step,
                                voice: Some(voice),
                            },
                        );
                    }
                }
            }
            for expanded in [false, true] {
                page.tools = expanded;
                for (tool, key) in buttons(ch, expanded) {
                    check(&page, key, Hit::Tool(tool));
                }
            }
        }
    }

    #[test]
    fn a_playhead_crossing_a_bar_leaves_the_grid_notes_and_tools_intact() {
        let mut controls = Controls::new();
        controls.page = Page::Seq;
        controls.settings.transport.bpm = 120;
        controls.settings.transport.toggle();
        let meters = Meters::new();
        let mut retained = [0; PIXELS];
        let mut fresh = [0; PIXELS];
        for (ch, instrument, expanded) in [
            (0, Instrument::Tb303, false),
            (2, Instrument::Tr808, false),
            (3, Instrument::Tr909, true),
            (1, Instrument::Poly, false),
            (2, Instrument::Hoover, false),
            (0, Instrument::Guitar, false),
        ] {
            controls.channel = ch;
            controls.assign(ch, instrument);
            // The first light passes under a selected range and the
            // second under the cursor itself.
            controls.patterns.tool(ch, Tool::Mark);
            controls.patterns.turn_step(ch, 1);
            controls.patterns.tools = expanded;
            if instrument.is_polyphonic() {
                assert_eq!(controls.labels()[5], c"NOTES");
                controls.patterns.toggle_notes(ch);
                assert_eq!(controls.labels()[5], c"GRID");
                // A full stack with four-character accidentals exercises
                // the widest pitch labels on every bank.
                for number in [1, 3, 6, 8, 10, 127]
                    .into_iter()
                    .take(instrument.polyphony())
                {
                    controls.patterns.note_key(
                        ch,
                        wavegraph_core::midi::Note {
                            number,
                            velocity: 73,
                        },
                        false,
                    );
                }
            }
            let mut cache = Display::new();
            let mut rack = Rack::new(48_000.0);
            rack.sequence.transport(controls.settings.transport);
            // 120 BPM at 48 kHz gives 24,000 samples per beat, or 750
            // per 32-PPQN tick. Check the downbeat and the bar transition.
            for tick in 0..=128 {
                rack.sequence.tick(|_, _| {});
                if matches!(tick, 0 | 8 | 120 | 128) {
                    meters.publish(&rack, [0; 4], controls.patterns.assignments());
                    assert_eq!(
                        meters.position(
                            ch,
                            controls.settings.transport,
                            controls.patterns.assignments()[ch]
                        ),
                        Some((0, tick / 8))
                    );
                    cache.draw(&mut retained, &mut controls, &meters, &FLAT, [[255; 10]; 4]);
                    fresh.fill(0xbeef);
                    Display::new().draw(&mut fresh, &mut controls, &meters, &FLAT, [[255; 10]; 4]);
                    assert!(retained == fresh, "channel {ch}, tick {tick}");
                }
                assert_eq!(rack.sequence.advance(750), 750);
            }
        }
    }
}
