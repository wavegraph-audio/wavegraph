//! Per-key editing for polyphonic instruments. The cards always follow
//! ascending pitch. Keep the same row of steps under all six cards
//! so a musician can move through a bar without leaving the editor.

use super::{
    BAR, Frame, Hit, Instrument, PatternPage, Point, Rect, digits, fill, ink, label, note_name,
    rect, scheme,
};
use crate::panel::hoover;
use core::fmt::Write as _;
use heapless::String;
use wavegraph_core::midi::Note;
use wavegraph_ui::{
    embedded::rgb565,
    embedded_graphics::prelude::Point as Pixel,
    lettering::{HEADING, LEGEND},
    palette::rack::{self, BACK, EDGE, INK, LEVEL, MUTED, PLATE, TEXT},
};

const REMOVE: Rect = rect(387, 211, 89, 33);

pub(super) fn color(instrument: Instrument) -> u32 {
    if instrument == Instrument::Hoover {
        hoover::SKY
    } else {
        scheme(instrument).accent
    }
}

fn cards(instrument: Instrument) -> impl Iterator<Item = (usize, Rect)> {
    let count = instrument.polyphony();
    let width = 474 / u32::try_from(count).expect("voice count");
    (0..count).map(move |i| {
        let left =
            4 + i32::try_from(i).expect("voice index") * i32::try_from(width).expect("card width");
        (i, rect(left, 95, width - 3, 111))
    })
}

pub(super) fn ribbon(step: u8) -> Rect {
    let i = i32::from(step);
    rect(4 + 29 * i + 3 * (i / 4), 250, 27, 26)
}

impl PatternPage {
    pub(super) fn chord_hit(&self, ch: usize, point: Point) -> Option<Hit> {
        if REMOVE.contains(point) {
            return self.target_note(ch).map(|_| Hit::RemoveNote);
        }
        if let Some((i, _)) = cards(self.instrument(ch)).find(|(_, key)| key.contains(point)) {
            return (i <= self.last_slot(ch)).then_some(Hit::Note(i));
        }
        (0..BAR)
            .find(|&step| ribbon(step).contains(point))
            .map(|step| Hit::Step { step, voice: None })
    }

    pub(super) fn chord_info(&self, frame: &mut Frame<'_>, ch: usize) {
        let mut line = String::<32>::new();
        write!(line, "STEP {:02}", self.cursor(ch) % BAR + 1).expect("step number");
        let cell = self.current(ch);
        match cell {
            Some(c) if c.slide => line.push_str("    TIE").expect("tie"),
            Some(c) => write!(line, "    GATE {}/8", c.gate).expect("gate"),
            None => write!(
                line,
                "    REST  {}",
                note_name(Some(self.pitch(ch)), &mut [0; 4])
            )
            .expect("rest"),
        }
        frame.label(5, 63, &line, HEADING, BACK, TEXT);
        let status = self.status(ch);
        if !status.is_empty() {
            frame.label(5, 79, status, LEGEND, BACK, rack::HOT);
        } else if let Some(c) = cell {
            line.clear();
            // A negative-octave pitch such as C#-1 can occupy four
            // characters. Even six of those fit with single spaces.
            let separator = if c.len() == 6 { " " } else { "  " };
            for n in c.voicing().into_iter().flatten() {
                if !line.is_empty() {
                    line.push_str(separator).expect("spacing");
                }
                line.push_str(note_name(Some(n.number), &mut [0; 4]))
                    .expect("six pitches");
            }
            frame.label(5, 79, &line, LEGEND, BACK, color(self.instrument(ch)));
        } else {
            frame.label(
                5,
                79,
                if self.editing_notes() {
                    "PLAY KEY OR TAP ADD"
                } else {
                    "SHIFT+TAP SELECT"
                },
                LEGEND,
                BACK,
                rack::HOT,
            );
        }
    }

    pub(super) fn draw_chord(&self, frame: &mut Frame<'_>, ch: usize, bar: u8) {
        let instrument = self.instrument(ch);
        let tint = color(instrument);
        let current = self.current(ch).map(|c| c.voicing());
        let last = self.last_slot(ch);
        let selected = self.note_index(ch);
        for (i, key) in cards(instrument) {
            let note = current.and_then(|voicing| voicing[i]);
            let active = selected == i;
            let (bg, fg, accent) = if active {
                (LEVEL, INK, INK)
            } else {
                (PLATE, TEXT, tint)
            };
            let mid = key.center().x;
            fill(frame, key, bg);
            let stripe = if active {
                TEXT
            } else if note.is_some() {
                tint
            } else {
                EDGE
            };
            fill(
                frame,
                rect(key.origin.x, key.origin.y, key.width, 3),
                stripe,
            );
            let mut text = String::<6>::new();
            write!(text, "NOTE {}", i + 1).expect("one digit voice number");
            frame.center(
                mid,
                104,
                &text,
                LEGEND,
                bg,
                if i > last { MUTED } else { accent },
            );
            if let Some(n) = note {
                draw_note(frame, key, n, bg, fg, accent);
            } else if i == last {
                frame.fill(mid - 9, 139, 19, 3, fg);
                frame.fill(mid - 1, 131, 3, 19, fg);
                frame.center(mid, 158, "ADD", HEADING, bg, fg);
                frame.center(mid, 181, "PLAY KEY", LEGEND, bg, fg);
            } else {
                frame.center(mid, 142, "--", HEADING, bg, EDGE);
            }
        }
        for (x, lbl, action) in [
            (5, "1", "STEP"),
            (92, "2", "NOTE"),
            (178, "B", "PITCH"),
            (271, "3", "VELOCITY"),
        ] {
            let color = if lbl == "1" { MUTED } else { LEVEL };
            frame.fill(x, 212, 17, 16, color);
            frame.center(x + 8, 213, lbl, HEADING, color, INK);
            frame.label(x + 23, 213, action, HEADING, BACK, TEXT);
        }
        frame.label(
            5,
            234,
            "KEYS ADD OR UPDATE     SHIFT + KEY REMOVES PITCH",
            LEGEND,
            BACK,
            MUTED,
        );
        let (bg, fg) = if self.target_note(ch).is_some() {
            (0x73372D, 0xFFA690)
        } else {
            (PLATE, MUTED)
        };
        fill(frame, REMOVE, bg);
        label(frame, REMOVE, "REMOVE", HEADING, bg, fg);
        for step in 0..BAR {
            let absolute = bar * BAR + step;
            let (bg, fg) = if absolute == self.cursor(ch) {
                (LEVEL, INK)
            } else if self.cell(ch, absolute, 0).is_some() {
                (tint, INK)
            } else {
                (PLATE, MUTED)
            };
            let key = ribbon(step);
            fill(frame, key, bg);
            label(frame, key, &digits(step + 1), HEADING, bg, fg);
            if self.span(ch).is_some_and(|s| s.indices().contains(&step)) {
                fill(
                    frame,
                    rect(key.origin.x, key.origin.y, key.width, 2),
                    rack::HOT,
                );
            }
        }
    }
}

fn draw_note(frame: &mut Frame<'_>, key: Rect, note: Note, bg: u32, fg: u32, accent: u32) {
    let mid = key.center().x;
    let mut buf = [0; 4];
    let pitch = note_name(Some(note.number), &mut buf);
    let half_width = i32::try_from(HEADING.width() * pitch.len()).expect("pitch width");
    frame.text(
        Pixel::new(mid - half_width, 121),
        pitch,
        HEADING,
        2,
        ink(rgb565(bg), rgb565(fg)),
    );
    let mut velocity = String::<5>::new();
    write!(velocity, "V {:03}", note.velocity).expect("MIDI velocity");
    frame.center(mid, 157, &velocity, HEADING, bg, fg);

    // Six pixels per division with eight pixels of margin on each
    // side. A nonzero attack gets at least one lit bar.
    let ticks = i32::try_from((key.width - 16) / 6).expect("meter width");
    let left = mid - ticks * 3;
    let active = ((i32::from(note.velocity) * ticks + 63) / 127).max(1);
    let dim = if bg == LEVEL { 0x56B593 } else { EDGE };
    for i in 0..ticks {
        frame.fill(
            left + i * 6,
            178,
            4,
            16,
            if i < active { accent } else { dim },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sequence::page::Tool;

    fn check(page: &PatternPage, key: Rect, expected: Option<Hit>) {
        let Point { x, y } = key.origin;
        let right = x + i32::try_from(key.width).expect("key width");
        let bottom = y + i32::try_from(key.height).expect("key height");
        assert_eq!(page.hit(0, x, y), expected);
        assert_eq!(page.hit(0, right - 1, bottom - 1), expected);
        assert_eq!(page.hit(0, right, y), None);
        assert_eq!(page.hit(0, x, bottom), None);
    }

    #[test]
    fn touch_cards_only_enable_occupied_notes_and_the_first_vacancy() {
        let mut page = PatternPage::default();
        for instrument in [
            Instrument::Poly,
            Instrument::Hoover,
            Instrument::Guitar,
            Instrument::Supersaw,
        ] {
            page.assign(0, instrument);
            page.tool(0, Tool::New);
            page.tool(0, Tool::New);
            page.toggle_notes(0);
            check(&page, REMOVE, None);
            for (i, key) in cards(instrument) {
                check(&page, key, (i == 0).then_some(Hit::Note(i)));
            }
            for (i, key) in cards(instrument) {
                check(&page, key, Some(Hit::Note(i)));
                page.touch(0, Hit::Note(i), false);
                page.release(0, u8::MAX);
                assert_eq!(page.current(0).expect("added note").len(), i + 1);
            }
            check(&page, REMOVE, Some(Hit::RemoveNote));
            let before = page.current(0).expect("present chord").voicing();
            page.touch(0, Hit::Note(1), false);
            assert!(page.drag(0, 12));
            page.release(0, u8::MAX);
            let mut expected = before;
            expected[1].as_mut().expect("second note").velocity += 12;
            assert_eq!(page.current(0).expect("present chord").voicing(), expected);
            page.touch(0, Hit::RemoveNote, false);
            let after = page.current(0).expect("present chord").voicing();
            assert_eq!(after[0], before[0]);
            assert_eq!(after[1], before[2]);
            for step in 0..BAR {
                let hit = Hit::Step { step, voice: None };
                check(&page, ribbon(step), Some(hit));
                page.touch(0, hit, false);
                page.release(0, u8::MAX);
                assert_eq!(page.cursor(0), step);
            }
            assert_eq!(page.cell(0, 0, 0).expect("present chord").voicing(), after);
            assert!(page.current(0).is_none());
            check(&page, REMOVE, None);
        }
    }
}
