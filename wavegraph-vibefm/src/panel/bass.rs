//! Silver 303 plate with a six-knob strip and an inset output scope.

use super::{Frame, ink};
use core::fmt::Write as _;
use heapless::String;
use wavegraph_303::{
    Message, Parameter, Program,
    ui::{
        rack,
        touch::{self, Cell},
    },
};
use wavegraph_ui::{
    Embedded,
    embedded::{
        rgb565,
        tb303::{DIAL, OXIDE},
    },
    embedded_graphics::{
        prelude::{Drawable, Point, Primitive},
        primitives::{Line, PrimitiveStyle, Triangle},
    },
    lettering::{BASS_LINE, HEADING, LEGEND, TB303},
    palette::TB303 as PLATE,
};

const ENCODERS: [&str; 4] = ["1", "2", "3", "4"];
const SILVER: u32 = 0xCACBCB;
const LOWER: u32 = 0xD8D9D8;
const CHARCOAL: u32 = 0x292B2C;
const WHITE: u32 = 0xFDFCF6;
const DARK: u32 = 0x1B1D1F;
const RED: u32 = 0xA62E24;

fn legend(frame: &mut Frame<'_>, cell: Cell, assigned: bool, x: i32, y: i32, paper: u32) {
    let print = if paper == CHARCOAL { WHITE } else { DARK };
    let name = match cell.parameter {
        Parameter::Resonance => "RESO",
        Parameter::Overdrive if assigned => "DRIVE",
        _ => cell.label(),
    };
    let mid = if assigned { x + 8 } else { x };
    if assigned {
        let width = i32::try_from(HEADING.width() * name.len()).expect("panel legend");
        let left = mid - width / 2 - 17;
        let number = ENCODERS[usize::from(cell.encoder)];
        frame.fill(left, y, 12, 13, RED);
        frame.center(left + 6, y, number, HEADING, RED, WHITE);
    }
    frame.center(mid, y, name, HEADING, paper, print);
}

// Fit the full native range in eight glyphs. Keep sub-millisecond precision
// for attacks that cannot be represented in tenths of a millisecond.
fn reading(message: Message) -> String<16> {
    let (n, unit) = touch::readout(message).expect("rotary control");
    let mut text = String::<16>::new();
    match unit {
        "%" => write!(text, "{n}%"),
        "US" if n % 100 == 0 => write!(text, "{}.{} MS", n / 1000, n % 1000 / 100),
        "CENTS" if !(-9..=99).contains(&n) => write!(text, "{n} CT"),
        "SEMI" => write!(text, "{n} ST"),
        _ => write!(text, "{n} {unit}"),
    }
    .expect("panel value fits");
    text
}

fn knob(frame: &mut Frame<'_>, cell: Cell, view: &View, message: Message, assigned: bool) {
    let x = cell.bounds.origin.x;
    let y = cell.bounds.origin.y;
    let top = y == 70;
    let paper = if top { SILVER } else { LOWER };
    frame.rect(x, y, cell.bounds.width, cell.bounds.height, rgb565(paper));
    let dial = cell.dial(0, DIAL);
    let cx = dial.center.x;
    let cy = dial.center.y;
    if top {
        frame.rect(x, y, cell.bounds.width, 19, rgb565(CHARCOAL));
        legend(frame, cell, assigned, cx, y + 3, CHARCOAL);
    } else {
        legend(frame, cell, assigned, cx, y + 8, paper);
    }

    // The cap follows the stored sound. Only the red mark and readout
    // follow automation, so the user can see the setting they will return to.
    let art = rack::DialArt::full_size(dial.center);
    let mut painter = Embedded::new(&mut *frame);
    let Ok(()) = art.paint_body(&mut painter, rgb565);
    let position = rack::position(&view.program, cell.parameter);
    let [a, b, c, d] = art.pointer_pixels(position).map(Point::from);
    for triangle in [Triangle::new(a, b, c), Triangle::new(a, c, d)] {
        let Ok(()) = triangle
            .into_styled(PrimitiveStyle::with_fill(DIAL.pointer))
            .draw(painter.target_mut());
    }
    let clip = view.automation[cell.parameter as usize];
    if clip <= 127 {
        let tip = wavegraph_ui::dial_pointer(clip, 127);
        frame.rect(
            cx + tip.x * 27 / 7 - 2,
            cy + tip.y * 23 / 7 - 2,
            5,
            5,
            OXIDE,
        );
    }
    let glass = cy + if top { 26 } else { 29 };
    frame.fill(cx - 32, glass, 64, 18, 0xECEDE9);
    frame.fill(cx - 32, glass, 64, 17, 0x717373);
    frame.fill(cx - 31, glass + 1, 62, 16, CHARCOAL);
    frame.center(cx, glass + 2, &reading(message), HEADING, CHARCOAL, WHITE);
}

// Both switches use the same recessed slot and grooved ivory thumb.
fn slider(frame: &mut Frame<'_>, cx: i32, cy: i32, travel: i32, offset: i32) {
    let x = cx - travel / 2 - 13;
    let y = cy - 10;
    let width = travel + 26;
    frame.fill(x, y, width, 21, 0xF5F6F2);
    frame.fill(x, y, width, 20, 0x7D7F7F);
    frame.fill(x + 1, y + 1, width - 2, 18, 0x121313);
    frame.fill(x + 2, y + 3, width - 4, 15, 0x2B2C2D);
    let left = x + 3 + offset;
    frame.fill(left + 2, y + 3, 20, 16, 0x08090A);
    frame.fill(left, y + 2, 20, 15, 0xBAB9B2);
    frame.fill(left, y + 2, 20, 13, WHITE);
    for groove in [5, 9, 13] {
        frame.fill(left + groove, y + 4, 2, 9, 0x666764);
        frame.fill(left + groove, y + 4, 1, 9, DARK);
    }
}

fn wave(frame: &mut Frame<'_>, cell: Cell, active: Message, assigned: bool) {
    let bounds = cell.bounds;
    let y = bounds.center().y;
    let (_, _, right) = cell.stops().nth(1).expect("square stop");
    let x = right.origin.x;
    frame.rect(
        bounds.origin.x,
        bounds.origin.y,
        bounds.width,
        bounds.height - 1,
        rgb565(SILVER),
    );
    legend(frame, cell, assigned, bounds.origin.x + 27, y - 6, SILVER);
    let square = active == Parameter::Waveform.message(127);
    let mut symbol = |selected: bool, points: &[(i32, i32)]| {
        let (color, width) = if selected { (DARK, 3) } else { (0x626668, 2) };
        let style = PrimitiveStyle::with_stroke(rgb565(color), width);
        for pair in points.windows(2) {
            let (x0, y0) = pair[0];
            let (x1, y1) = pair[1];
            let Ok(()) = Line::new(Point::new(x + x0, y + y0), Point::new(x + x1, y + y1))
                .into_styled(style)
                .draw(frame);
        }
    };
    symbol(!square, &[(-69, 7), (-38, -7), (-38, 7)]);
    symbol(
        square,
        &[(37, 7), (44, 7), (44, -7), (60, -7), (60, 7), (68, 7)],
    );
    slider(frame, x, y, 30, if square { 30 } else { 0 });
}

fn muffler(frame: &mut Frame<'_>, cell: Cell, active: Message, assigned: bool) {
    let bounds = cell.bounds;
    let x = bounds.center().x;
    let y = bounds.origin.y + 65;
    frame.rect(
        bounds.origin.x,
        bounds.origin.y,
        bounds.width,
        bounds.height,
        rgb565(LOWER),
    );
    legend(frame, cell, assigned, x, bounds.origin.y + 8, LOWER);
    let mut offset = 0;
    for (i, (label, position, _)) in (0..).zip(cell.stops()) {
        let selected = cell.parameter.message(position) == active;
        if selected {
            offset = i * 23;
        }
        let color = if selected { RED } else { DARK };
        frame.center(x + (i - 1) * 23, y - 29, label, LEGEND, LOWER, color);
    }
    slider(frame, x, y, 46, offset);
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct View {
    pub(super) program: Program,
    pub(super) automation: [u8; 10],
    pub(super) bank: u8,
}

pub(super) fn draw(frame: &mut Frame<'_>, view: &View, previous: Option<&View>) {
    if previous.is_none() {
        frame.fill(0, 32, 480, 134, SILVER);
        frame.fill(0, 69, 480, 1, WHITE);
        frame.fill(0, 166, 480, 1, PLATE.seam);
        frame.fill(0, 167, 480, 1, WHITE);
        frame.fill(0, 168, 480, 114, LOWER);
        let print = ink(rgb565(SILVER), rgb565(DARK));
        frame.mask(Point::new(12, 41), TB303, 1, print);
        frame.mask(Point::new(101, 42), BASS_LINE, 1, print);
        frame.fill(204, 51, 64, 1, PLATE.seam);

        // The glass is updated independently. Leave it untouched when
        // redrawing a dial or changing the active encoder bank.
        frame.fill(245, 175, 226, 99, 0xF6F5F3);
        frame.fill(245, 175, 226, 98, PLATE.seam);
        frame.fill(246, 176, 224, 96, DARK);
    }
    for cell in touch::cells() {
        let index = cell.parameter as usize;
        let base = view.program.message(cell.parameter);
        let assigned = touch::bank(cell.parameter) == view.bank;
        let clip = view.automation[index];
        if previous.is_some_and(|old| {
            old.automation[index] == clip
                && old.program.message(cell.parameter) == base
                && (touch::bank(cell.parameter) == old.bank) == assigned
        }) {
            continue;
        }
        let message = if clip <= 127 {
            cell.parameter.message(clip)
        } else {
            base
        };
        match cell.parameter {
            Parameter::Waveform => wave(frame, cell, message, assigned),
            Parameter::Muffler => muffler(frame, cell, message, assigned),
            _ => knob(frame, cell, view, message, assigned),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::PIXELS;

    #[test]
    fn sounding_values_fit_a_single_window() {
        assert_eq!(reading(Message::Resonance(0.86)).as_str(), "86%");
        assert_eq!(reading(Message::AttackSeconds(0.0015)).as_str(), "1.5 MS");
        assert_eq!(reading(Message::AttackSeconds(0.00123)).as_str(), "1230 US");
        for cell in touch::cells().filter(|c| touch::bank(c.parameter) < 2) {
            for position in 0..=127 {
                let value = reading(cell.parameter.message(position));
                assert!(value.len() * HEADING.width() <= 62, "{value}");
            }
        }
    }

    #[test]
    fn all_eight_tiles_use_the_full_rack_scale_and_repaint_the_moving_pointer() {
        let mut pixels = [0; PIXELS];
        let mut view = View {
            program: Program::default(),
            automation: [u8::MAX; 10],
            bank: 0,
        };
        for cell in touch::cells().filter(|c| touch::bank(c.parameter) < 2) {
            let center = cell.dial(0, DIAL).center;
            let pixel = |x: i32, y: i32| {
                usize::try_from((center.y + y) * 480 + center.x + x).expect("panel pixel")
            };
            use wavegraph_ui::embedded_graphics::pixelcolor::IntoStorage;
            let previous = view;
            assert!(view.program.set(cell.parameter.message(0)));
            draw(&mut Frame(&mut pixels), &view, None);
            assert_eq!(pixels[pixel(0, -22)], DIAL.tick.into_storage());
            assert_eq!(pixels[pixel(-6, 2)], DIAL.pointer.into_storage());
            let low = view;
            assert!(view.program.set(cell.parameter.message(127)));
            draw(&mut Frame(&mut pixels), &view, Some(&low));
            assert_ne!(pixels[pixel(-6, 2)], DIAL.pointer.into_storage());
            assert_eq!(pixels[pixel(4, 2)], DIAL.pointer.into_storage());
            view = previous;
        }
    }

    #[test]
    fn bank_and_switch_edits_restore_the_same_panel_as_a_fresh_draw() {
        let mut retained = [0; PIXELS];
        let mut fresh = [0; PIXELS];
        let mut view = View {
            program: Program::default(),
            automation: [255; 10],
            bank: 0,
        };
        draw(&mut Frame(&mut retained), &view, None);
        let trace = [63; crate::scope::WIDTH];
        super::super::scope(&mut Frame(&mut retained), &trace);
        for (bank, parameter) in [
            (1, Parameter::Tuning),
            (2, Parameter::Muffler),
            (0, Parameter::Waveform),
            (1, Parameter::Overdrive),
            (2, Parameter::Cutoff),
        ] {
            let previous = view;
            view.automation[parameter as usize] = 127;
            view.bank = bank;
            draw(&mut Frame(&mut retained), &view, Some(&previous));
            draw(&mut Frame(&mut fresh), &view, None);
            super::super::scope(&mut Frame(&mut fresh), &trace);
            assert_eq!(retained.as_slice(), fresh.as_slice());
        }
    }
}
