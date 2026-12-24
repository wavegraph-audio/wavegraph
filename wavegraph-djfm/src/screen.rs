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

#[cfg(feature = "hercules")]
mod dialog;
#[cfg(feature = "browser")]
mod files;
#[cfg(feature = "browser")]
mod intro;
mod panel;
#[cfg(feature = "browser")]
mod record;
mod wave;

const WIDTH: usize = 240;
const RAIL: u16 = 48;
const HEAD: u16 = 118;
const MINT: Rgb565 = rgb565(0x6edecb);
const APRICOT: Rgb565 = rgb565(0xffaa66);
const DECK: [Rgb565; 2] = [MINT, APRICOT];
const WHITE: Rgb565 = rgb565(rack::TEXT);
const MUTED: Rgb565 = rgb565(rack::MUTED);

// Keep the side rails close to the black waveform lanes. Neutral steps
// of eight survive RGB565 quantization even on the five-bit channels.
const INK: Rgb565 = rgb565(0x080808);
const BACK: Rgb565 = rgb565(0x101010);
const PLATE: Rgb565 = rgb565(0x181818);
const SELECTED_PLATE: Rgb565 = rgb565(0x282828);
const EDGE: Rgb565 = rgb565(0x404040);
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
    #[cfg(feature = "hercules")]
    dialogs: dialog::Dialogs,
    #[cfg(feature = "browser")]
    page: Option<crate::browser::View>,
    #[cfg(feature = "browser")]
    next: Option<crate::browser::View>,
    #[cfg(feature = "browser")]
    live: [record::Stamp; 2],
}

impl Screen {
    pub(crate) const fn new() -> Self {
        Self {
            previous: None,
            #[cfg(feature = "hercules")]
            dialogs: dialog::Dialogs::new(),
            #[cfg(feature = "browser")]
            page: None,
            #[cfg(feature = "browser")]
            next: None,
            #[cfg(feature = "browser")]
            live: [record::Stamp::EMPTY; 2],
        }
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
        #[cfg(feature = "browser")]
        if let Some(block) = status.splash
            && !controls.browser.open
            && controls.browser.home == 0
            && !controls.diagnostics
        {
            // No part of the retained mixer survives a full-screen splash.
            self.previous = None;
            canvas.intro(block);
            let mut dirty = [None; 6];
            dirty[0] = Some(Area::new(0, 0, 240, 240));
            return dirty;
        }
        #[cfg(feature = "hercules")]
        if self.dialogs.update(
            status,
            #[cfg(feature = "browser")]
            controls,
            #[cfg(feature = "browser")]
            self.next.as_ref(),
        ) {
            self.previous = None;
        }
        let dirty = self.content(
            &mut canvas,
            controls,
            status,
            #[cfg(feature = "browser")]
            crate::stream::trace,
        );
        #[cfg(feature = "hercules")]
        self.dialogs.paint(&mut canvas, &dirty);
        dirty
    }

    fn content(
        &mut self,
        canvas: &mut Canvas<'_>,
        controls: &Controls,
        status: Status,
        #[cfg(feature = "browser")] trace_for: impl Fn(usize) -> crate::stream::Trace,
    ) -> [Option<Area>; 6] {
        let mut dirty = [None; 6];
        let (old, prior) = self.previous.unwrap_or((*controls, status));
        #[cfg(feature = "browser")]
        {
            if controls.browser.open {
                return self.files(canvas, controls, status);
            }
            if old.browser.open || self.changed(0) || self.changed(1) {
                self.previous = None;
            }
            // LOAD, HOME, and a late analysis read may all land between
            // frames. Adopt incoming titles even with the picker closed.
            if let Some(page) = self.next.take() {
                self.page = Some(page);
            }
        }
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
            canvas.rect(119, top, 2, 240 - top, PLATE);
        }

        // Platter ticks and the crossfader can change every poll. Only
        // redraw the knobs when a displayed value or assignment changes.
        let effects = |d: Settings| (d.channel, d.amount, d.beat, d.enabled, d.depth, d.division);
        let repaint = layout
            || old.pending != controls.pending
            || (0..2).any(|i| {
                let (a, b) = (old.decks[i], controls.decks[i]);
                if fx {
                    effects(a) != effects(b)
                } else {
                    a.gain != b.gain
                }
            });
        if repaint {
            canvas.strip(mix, controls);
            dirty[1] = Some(Area::new(0, mix, 240, top - mix));
        }
        if repaint || prior.levels != status.levels {
            let meters = canvas.meters(mix, fx, status.levels);
            dirty[1].get_or_insert(meters);
        }

        let metrics = |s: Status| {
            (
                s.render_us,
                s.xruns,
                s.fps,
                #[cfg(feature = "hercules")]
                (s.link, s.rx, s.tx, s.gaps),
                #[cfg(feature = "browser")]
                (s.midi, s.usb_fault, s.starvation),
            )
        };
        if controls.diagnostics && (layout || metrics(prior) != metrics(status)) {
            canvas.diagnostics(mix, status);
            dirty[4] = Some(Area::new(0, 0, 240, mix));
        }

        for i in 0..2 {
            let d = controls.decks[i];
            let previous = old.decks[i];
            let row = status.rows[i];
            let before = prior.rows[i];
            if !controls.diagnostics {
                let y = if i == 0 { 0 } else { mix / 2 };
                let focus = controls.focus == i;
                let title = layout
                    || old.focus != controls.focus
                    || d.playing != previous.playing
                    || panel::indicators(d) != panel::indicators(previous);
                #[cfg(feature = "browser")]
                let title = title || d.usb_audio != previous.usb_audio;
                #[cfg(feature = "browser")]
                let usb = self
                    .track(i)
                    .map(|track| track.title.as_str())
                    .or(d.usb.then_some("EMPTY"));
                #[cfg(not(feature = "browser"))]
                let usb = None;
                if title {
                    canvas.title(i, y, d, focus, usb);
                    dirty[4 + i] = Some(Area::new(0, y, 240, 18));
                }
                // MIDI traffic changes only HOME's counters. The two artist
                // cells track the link and the crossfader independently.
                #[cfg(feature = "hercules")]
                if title
                    || (i == 0 && prior.link != status.link)
                    || (i == 1 && old.crossfader != controls.crossfader)
                {
                    let cell = canvas.controller(
                        i,
                        y,
                        focus,
                        status.link,
                        controls.crossfader,
                        usb.is_some(),
                    );
                    dirty[4 + i].get_or_insert(cell);
                }
                if usb.is_none() && controls.overview {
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

            #[cfg(feature = "browser")]
            if let Some(track) = self.track(i) {
                let trace = if d.usb_audio == crate::stream::State::Ready {
                    trace_for(i)
                } else {
                    crate::stream::Trace::EMPTY
                };
                let old = self.live[i];
                let live = record::Stamp::from_trace(&trace);
                // PWAV is a whole-song preview. Never use its presence
                // to suppress sample-clock motion in the detail lane.
                if layout || old.window != live.window {
                    canvas.live_lane(i, top, &trace);
                    dirty[0] = Some(if dirty[0].is_some() {
                        Area::new(RAIL, top, 144, 240 - top)
                    } else {
                        Area::new([RAIL, 120][i], top, 72, 240 - top)
                    });
                }
                if controls.overview
                    && !controls.diagnostics
                    && (layout
                        || old.cursor != live.cursor
                        || (track.overview.is_empty() && old.overview_end != live.overview_end))
                {
                    let y = if i == 0 { 0 } else { mix / 2 };
                    let peaks = if track.overview.is_empty() {
                        &trace.overview[..]
                    } else {
                        &track.overview[..]
                    };
                    canvas.usb_overview(i, y + 18, peaks, live.cursor);
                    dirty[4 + i] = Some(if dirty[4 + i].is_some() {
                        Area::new(0, y, 240, 28)
                    } else {
                        Area::new(0, y + 18, 240, 10)
                    });
                }
                let rail = layout
                    || old.window.0 != live.window.0
                    || (old.bpm != live.bpm && track.bpm == 0)
                    || (old.key != live.key && track.key.is_empty());
                if rail {
                    canvas.usb_info(i, top, track, live);
                }
                if rail
                    || d.usb_audio != previous.usb_audio
                    || d.playing != previous.playing
                    || d.pitch != previous.pitch
                    || prior.elapsed[i] != status.elapsed[i]
                {
                    let transport = canvas.usb_transport(i, d, status.elapsed[i]);
                    dirty[2 + i] = Some(if rail {
                        Area::new(transport.x, top, RAIL, 240 - top)
                    } else {
                        transport
                    });
                }
                self.live[i] = live;
                continue;
            }
            #[cfg(feature = "browser")]
            if cfg!(target_os = "none") || d.usb {
                if layout {
                    let hint = if fx { "SEQ LOAD" } else { "SEL LOAD" };
                    canvas.small([83, 156][i], 168, hint, DECK[i]);
                }
                continue;
            }

            // Only the playhead and tempo affect the recorded trace.
            // Coalesce adjacent scrolling decks into one DMA window.
            if layout || row != before || d.pitch != previous.pitch {
                let lane = canvas.wave(i, top, row, d);
                dirty[0] = Some(if dirty[0].is_some() {
                    Area::new(RAIL, top, 144, 240 - top)
                } else {
                    lane
                });
            }

            let clocks = panel::clocks(row, d.pitch);
            let changed =
                layout || d.pitch != previous.pitch || panel::motion(d) != panel::motion(previous);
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
    #[cfg(feature = "hercules")]
    use crate::radio::LinkState;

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
            #[cfg(feature = "hercules")]
            match n {
                1 => status.link = LinkState::Scanning,
                2 => status.link = LinkState::Connecting,
                3 => status.link = LinkState::Discovering,
                4 => status.link = LinkState::Passkey(42),
                5 => status.link = LinkState::Ready(true),
                6 => controls.crossfader = 0,
                7 => controls.crossfader = 127,
                11 => status.link = LinkState::Reset,
                12 => status.link = LinkState::Failed(fm1_bluetooth::StartError::Calibration),
                13 => status.link = LinkState::PairFailed(5),
                14 => status.link = LinkState::Ready(false),
                _ => {}
            }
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

    #[cfg(feature = "hercules")]
    #[test]
    fn dialogs_cover_motion_and_restore_the_latest_deck_pixels_across_wrap() {
        let mut screen = Screen::new();
        let controls = Controls::new();
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut status = Status {
            peer: Some(crate::radio::PeerName::from_report(b"DJControl Mix Ultra")),
            link: LinkState::Ready(false),
            ticks: u32::MAX - 10,
            ..Status::default()
        };
        screen.draw(&mut frame, &controls, status);
        assert_eq!(frame[85 * WIDTH + 16], MINT);
        status.rows = [32, 42];
        status.link = LinkState::Ready(true);
        status.ticks = 100;
        screen.draw(&mut frame, &controls, status);
        assert_eq!(frame[85 * WIDTH + 16], MINT);
        status.ticks = 190;
        screen.draw(&mut frame, &controls, status);
        assert_ne!(frame[85 * WIDTH + 16], MINT);
        status.peer = None;
        status.link = LinkState::Scanning;
        screen.draw(&mut frame, &controls, status);
        assert_eq!(frame[85 * WIDTH + 16], APRICOT);
        status.ticks = 390;
        screen.draw(&mut frame, &controls, status);
        let mut fresh = [Rgb565::BLACK; WIDTH * WIDTH];
        Screen::new().draw(&mut fresh, &controls, status);
        assert!(frame == fresh);
        assert_eq!(screen.draw(&mut frame, &controls, status), [None; 6]);
    }

    #[cfg(feature = "hercules")]
    #[test]
    fn platter_and_panel_show_the_combined_motion() {
        let mut deck = Controls::new().decks[0];
        deck.playing = true;
        deck.bend = -40;
        assert_eq!(panel::motion(deck), "DRAG");
        deck.nudge = 1;
        assert_eq!(panel::motion(deck), "PLAY");
        deck.hold = true;
        assert_eq!(panel::motion(deck), "HOLD");
        deck.scrub = 1;
        assert_eq!(panel::motion(deck), "FWD");
    }

    #[cfg(feature = "hercules")]
    #[test]
    fn midi_counters_only_repaint_on_home() {
        let mut screen = Screen::new();
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut controls = Controls::new();
        let mut status = Status::default();
        screen.draw(&mut frame, &controls, status);
        status.rx = u32::MAX;
        status.gaps = u32::MAX;
        status.tx = u32::MAX;
        assert_eq!(screen.draw(&mut frame, &controls, status), [None; 6]);

        status.link = LinkState::Ready(false);
        controls.crossfader = 127;
        controls.decks[0].cross = 0;
        controls.decks[1].jog = 10;
        let dirty = screen.draw(&mut frame, &controls, status);
        assert_eq!(dirty[..4], [None; 4]);
        assert_eq!(dirty[4], Some(Area::new(107, 3, 60, 12)));
        assert_eq!(dirty[5], Some(Area::new(107, 31, 60, 12)));

        controls.diagnostics = true;
        for (overview, height) in [(true, 56), (false, 38)] {
            controls.overview = overview;
            screen.draw(&mut frame, &controls, status);
            let prior = frame;
            status.rx -= 1;
            let dirty = screen.draw(&mut frame, &controls, status);
            assert_eq!(dirty[4], Some(Area::new(0, 0, 240, height)));
            assert!(prior != frame);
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
