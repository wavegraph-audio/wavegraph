//! Keep the FM-1's display in step with the most recently played DAC block.
//!
//! The two waveforms move underneath a fixed playhead at row 118. GLO and FX
//! change how much of the *past* is visible, leaving the next kick in place.
//! CPU0 keeps one RGB565 image and sends only rectangles whose pixels changed.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Layout coordinates are bounded by 240, track positions by 4095 and pitch by 80 tenths of a percent."
)]

use crate::{
    Status,
    controls::{Bank, Beat, Channel, Controls, Settings},
};
use core::{convert::Infallible, fmt::Write as _};
use wavegraph_ui::{
    Dial, DialColors, Embedded, Paint, dial_pointer,
    embedded::rgb565,
    embedded_graphics::{
        mono_font::{
            MonoFont, MonoTextStyle,
            ascii::{FONT_6X10, FONT_7X13_BOLD},
        },
        pixelcolor::Rgb565,
        prelude::*,
        text::{Baseline, Text},
    },
    palette::{self, rack},
};

mod panel;
mod wave;

const WIDTH: usize = 240;
const RAIL: u16 = 48;
const HEAD: u16 = 118;
const MINT: Rgb565 = rgb565(0x6edecb);
const APRICOT: Rgb565 = rgb565(0xffaa66);
const DECK: [Rgb565; 2] = [MINT, APRICOT];
const INK: Rgb565 = rgb565(rack::INK);
const WHITE: Rgb565 = rgb565(rack::TEXT);
const MUTED: Rgb565 = rgb565(rack::MUTED);
const BACK: Rgb565 = rgb565(rack::BACK);
const PLATE: Rgb565 = rgb565(rack::PLATE);
const EDGE: Rgb565 = rgb565(rack::EDGE);
type Pixels = [Rgb565; WIDTH * WIDTH];

/// A rectangle in the retained surface, with an inclusive top-left corner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Area {
    pub(crate) x: u16,
    pub(crate) y: u16,
    pub(crate) w: u16,
    pub(crate) h: u16,
}

impl Area {
    const fn new(x: u16, y: u16, w: u16, h: u16) -> Self {
        Self { x, y, w, h }
    }
}

struct Canvas<'a>(&'a mut Pixels);
impl OriginDimensions for Canvas<'_> {
    fn size(&self) -> Size {
        Size::new(240, 240)
    }
}

impl DrawTarget for Canvas<'_> {
    type Color = Rgb565;
    type Error = Infallible;
    fn draw_iter<I: IntoIterator<Item = Pixel<Rgb565>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Infallible> {
        for Pixel(p, color) in pixels {
            if let (Ok(x), Ok(y)) = (usize::try_from(p.x), usize::try_from(p.y))
                && x < WIDTH
                && y < WIDTH
            {
                self.0[y * WIDTH + x] = color;
            }
        }
        Ok(())
    }
}

impl Canvas<'_> {
    fn rect(&mut self, x: u16, y: u16, w: u16, h: u16, c: Rgb565) {
        for row in y..y + h {
            let base = usize::from(row) * WIDTH + usize::from(x);
            self.0[base..base + usize::from(w)].fill(c);
        }
    }
    fn label(&mut self, cx: u16, top: u16, font: &MonoFont<'_>, text: &str, c: Rgb565) {
        // Every label uses printable ASCII in a fixed-pitch font. Center
        // the complete character cells so changing digits cannot move a dial.
        let width = i32::try_from(font.character_size.width).expect("glyph width");
        let left = i32::from(cx) - width * i32::try_from(text.len()).expect("panel label") / 2;
        let at = Point::new(left, i32::from(top));
        let _ =
            Text::with_baseline(text, at, MonoTextStyle::new(font, c), Baseline::Top).draw(self);
    }
    fn small(&mut self, cx: u16, top: u16, text: &str, c: Rgb565) {
        self.label(cx, top, &FONT_6X10, text, c);
    }
    fn bold(&mut self, cx: u16, top: u16, text: &str, c: Rgb565) {
        self.label(cx, top, &FONT_7X13_BOLD, text, c);
    }
}

/// The prior snapshot belongs to the same buffer until the display is reset.
/// Transport positions drive only the trace, beat lamps, clocks and cursors.
#[derive(Debug)]
pub(crate) struct Screen {
    previous: Option<(Controls, Status)>,
}

impl Screen {
    pub(crate) const fn new() -> Self {
        Self { previous: None }
    }

    /// Return the changed waveform, VU, side rail and title rectangles.
    /// An idle deck incurs no transfer unless its controls change.
    pub(crate) fn draw(
        &mut self,
        buffer: &mut Pixels,
        controls: &Controls,
        status: Status,
    ) -> [Option<Area>; 6] {
        let mut canvas = Canvas(buffer);
        let mut dirty = [None; 6];
        let (old, prior) = self.previous.unwrap_or((*controls, status));
        let layout = self.previous.is_none()
            || old.bank != controls.bank
            || old.overview != controls.overview
            || old.diagnostics != controls.diagnostics;
        self.previous = Some((*controls, status));

        // Each title occupies 18 rows and one separator. The overview
        // expands that separator to ten rows. The FX strip costs 20 more.
        let mix = if controls.overview { 56 } else { 38 };
        let fx = controls.bank != Bank::Mix;
        let top = mix + if fx { 50 } else { 30 };
        if layout {
            canvas.0.fill(Rgb565::BLACK);
            canvas.rect(119, top, 2, 240 - top, rgb565(0x24272a));
        }

        // The deck controls and knob assignments change at human speed.
        // During steady playback only the lit segments need repainting.
        let repaint = layout || old.decks != controls.decks || old.pending != controls.pending;
        if repaint {
            canvas.strip(mix, controls);
            dirty[1] = Some(Area::new(0, mix, 240, top - mix));
        }
        if repaint || prior.levels != status.levels {
            let meters = canvas.meters(mix, fx, status.levels);
            dirty[1].get_or_insert(meters);
        }

        if controls.diagnostics
            && (layout
                || (prior.render_us, prior.xruns, prior.fps)
                    != (status.render_us, status.xruns, status.fps))
        {
            canvas.diagnostics(mix, status);
            dirty[4] = Some(Area::new(0, 0, 240, mix));
        }

        for i in 0..2 {
            let d = controls.decks[i];
            let row = status.rows[i];
            let before = prior.rows[i];
            let changed = layout || d != old.decks[i];
            if !controls.diagnostics {
                let y = if i == 0 { 0 } else { mix / 2 };
                if changed || old.focus != controls.focus {
                    canvas.title(i, y, d, controls.focus == i);
                    dirty[4 + i] = Some(Area::new(0, y, 240, 18));
                }
                if controls.overview {
                    let (start, end) = (wave::cursor(before), wave::cursor(row));
                    if layout || start != end {
                        let cursor = canvas.overview(i, y + 18, start, end, layout);
                        dirty[4 + i] = Some(if dirty[4 + i].is_some() {
                            Area::new(0, y, 240, 28)
                        } else {
                            cursor
                        });
                    }
                }
            }

            // Only the playhead and tempo affect the recorded trace.
            // Coalesce adjacent scrolling decks into one DMA window.
            if layout || row != before || d.pitch != old.decks[i].pitch {
                let lane = canvas.wave(i, top, row, d);
                dirty[0] = Some(if dirty[0].is_some() {
                    Area::new(RAIL, top, 144, 240 - top)
                } else {
                    lane
                });
            }

            let clocks = panel::clocks(row, d.pitch);
            if changed || row / 32 != before / 32 || clocks != panel::clocks(before, d.pitch) {
                dirty[2 + i] = Some(canvas.rail(i, top, row, d, clocks, changed));
            }
        }
        if layout {
            dirty = [None; 6];
            dirty[0] = Some(Area::new(0, 0, 240, 240));
        }
        dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_rectangles_match_fresh_images() {
        let mut screen = Screen::new();
        let mut controls = Controls::new();
        let mut status = Status::default();
        let mut framebuffer = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut lcd = framebuffer;
        let mut fresh = framebuffer;
        for (n, row) in [
            0, 1, 20, 31, 32, 190, 4095, 0, 3902, 15, 1024, 2201, 2048, 2047, 0,
        ]
        .into_iter()
        .enumerate()
        {
            // A focus or pitch change may coincide with the overview cursor
            // crossing a column. Exercise fast seeks, reversals and wrapping.
            status.rows = [row, 4095 - row];
            status.levels = [[0, 255], [u8::try_from(n * 16).expect("level"), 53]];
            match n {
                2 => controls.focus = 1,
                3 => controls.decks[0].pitch = 80,
                4 => controls.decks[1].pitch = -80,
                5 => controls.decks[1].gain = 100,
                8 => controls.bank = Bank::Fx,
                9 => controls.decks[0].amount = -50,
                10 => controls.bank = Bank::Edit,
                11 => controls.pending[1].beat = Beat::Flanger,
                12 => controls.overview = false,
                13 => controls.diagnostics = true,
                14 => controls.diagnostics = false,
                _ => {}
            }
            // Simulate exactly the subrectangles sent over SPI. Regenerating
            // an image from scratch must give the same pixels in every case.
            for area in screen
                .draw(&mut framebuffer, &controls, status)
                .into_iter()
                .flatten()
            {
                assert!(area.x + area.w <= 240 && area.y + area.h <= 240);
                for y in area.y..area.y + area.h {
                    let left = usize::from(y) * WIDTH + usize::from(area.x);
                    let span = left..left + usize::from(area.w);
                    lcd[span.clone()].copy_from_slice(&framebuffer[span]);
                }
            }
            Screen::new().draw(&mut fresh, &controls, status);
            assert!(lcd == fresh, "stale LCD pixels after transition {n}");
            assert_eq!(screen.draw(&mut framebuffer, &controls, status), [None; 6]);
        }
    }

    #[test]
    fn layout_only_changes_visible_history() {
        let mut controls = Controls::new();
        let status = Status {
            rows: [57, 4018],
            ..Status::default()
        };
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        Screen::new().draw(&mut frame, &controls, status);
        let reference = frame;
        for bank in [Bank::Mix, Bank::Fx, Bank::Edit] {
            for overview in [false, true] {
                controls.bank = bank;
                controls.overview = overview;
                Screen::new().draw(&mut frame, &controls, status);
                for y in 106..240 {
                    let span = y * WIDTH + 48..y * WIDTH + 192;
                    assert_eq!(&frame[span.clone()], &reference[span]);
                }
            }
        }
    }
}
