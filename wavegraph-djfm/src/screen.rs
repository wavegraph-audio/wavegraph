//! Keep the FM-1's display in step with the most recently played DAC block.
//!
//! The USB waveforms share a centered playhead. The ENV overviews and
//! FX or GLO strip resize the lanes but keep two seconds on each side.
//! CPU0 retains one image and sends only rectangles whose pixels changed.
//! USB uses one palette byte per pixel and expands it on the way to SPI.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Layout coordinates are bounded by 240, track positions by 4095 and pitch by 80 tenths of a percent."
)]

use crate::{
    Status,
    controls::{Bank, Beat, BeatFx, Channel, Controls, Route, Settings},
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

#[cfg(feature = "browser")]
mod dialog;
#[cfg(feature = "browser")]
mod files;
mod ink;
#[cfg(feature = "browser")]
mod intro;
#[cfg(feature = "led-lab")]
mod lab;
mod panel;
#[cfg(feature = "browser")]
mod record;
#[cfg(feature = "browser")]
mod waiting;
mod wave;

const WIDTH: usize = 240;
const RAIL: u16 = 48;
const HEAD: u16 = 118;
use ink::*;

#[cfg(all(feature = "browser", any(target_os = "none", test)))]
pub(crate) type Pixels = [Ink; WIDTH * WIDTH];
#[cfg(all(not(feature = "browser"), target_os = "none"))]
pub(crate) type Pixels = [Rgb565; WIDTH * WIDTH];

#[cfg(all(feature = "browser", any(target_os = "none", test)))]
pub(crate) const fn blank() -> Pixels {
    [BLACK; WIDTH * WIDTH]
}
#[cfg(all(not(feature = "browser"), target_os = "none"))]
pub(crate) const fn blank() -> Pixels {
    [Rgb565::BLACK; WIDTH * WIDTH]
}

/// Expand only changed pixels directly into the DMA row.
#[cfg(any(target_os = "none", all(test, feature = "browser")))]
#[inline]
fn pack(line: &mut [[u8; 2]], src: &[impl Copy + Into<Rgb565>]) {
    assert_eq!(line.len(), src.len());
    for (bytes, &pixel) in line.iter_mut().zip(src) {
        let color: Rgb565 = pixel.into();
        *bytes = color.into_storage().to_be_bytes();
    }
}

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

    /// The BSP supplies an absolute panel row and a slice starting at our
    /// left edge. Keep the framebuffer stride even for a narrow rectangle.
    #[cfg(any(target_os = "none", all(test, feature = "browser")))]
    #[inline]
    pub(crate) fn pack_row(self, pixels: &Pixels, y: u16, line: &mut [[u8; 2]]) {
        let (rows, _) = pixels.as_chunks::<WIDTH>();
        let tail = &rows[usize::from(y)][usize::from(self.x)..];
        pack(line, &tail[..usize::from(self.w)]);
    }

    /// The display reserves one transfer window for the mixer. Coalesce
    /// simultaneous knob and meter changes without entering either lane.
    fn include(self, dirty: &mut Option<Self>) {
        let Some(old) = *dirty else {
            *dirty = Some(self);
            return;
        };
        let x = self.x.min(old.x);
        let y = self.y.min(old.y);
        let right = (self.x + self.w).max(old.x + old.w);
        let bottom = (self.y + self.h).max(old.y + old.h);
        *dirty = Some(Self::new(x, y, right - x, bottom - y));
    }
}

struct Canvas<'a, P>(&'a mut [P; WIDTH * WIDTH]);
impl<P> OriginDimensions for Canvas<'_, P> {
    fn size(&self) -> Size {
        Size::new(240, 240)
    }
}

impl<P: Stored> DrawTarget for Canvas<'_, P> {
    type Color = Ink;
    type Error = Infallible;
    fn draw_iter<I: IntoIterator<Item = Pixel<Ink>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Infallible> {
        for Pixel(p, color) in pixels {
            if let (Ok(x), Ok(y)) = (usize::try_from(p.x), usize::try_from(p.y))
                && x < WIDTH
                && y < WIDTH
            {
                self.0[y * WIDTH + x] = color.into();
            }
        }
        Ok(())
    }
}

impl<P: Stored> Canvas<'_, P> {
    fn rect(&mut self, x: u16, y: u16, w: u16, h: u16, c: Ink) {
        let c = P::from(c);
        for row in y..y + h {
            let base = usize::from(row) * WIDTH + usize::from(x);
            self.0[base..base + usize::from(w)].fill(c);
        }
    }
    fn label(&mut self, cx: u16, top: u16, font: &MonoFont<'_>, text: &str, c: Ink) {
        // Every label uses printable ASCII in a fixed-pitch font. Center
        // the complete character cells so changing digits cannot move a dial.
        let width = i32::try_from(font.character_size.width).expect("glyph width");
        let left = i32::from(cx) - width * i32::try_from(text.len()).expect("panel label") / 2;
        let at = Point::new(left, i32::from(top));
        let _ =
            Text::with_baseline(text, at, MonoTextStyle::new(font, c), Baseline::Top).draw(self);
    }
    fn small(&mut self, cx: u16, top: u16, text: &str, c: Ink) {
        self.label(cx, top, &FONT_6X10, text, c);
    }
    fn bold(&mut self, cx: u16, top: u16, text: &str, c: Ink) {
        self.label(cx, top, &FONT_7X13_BOLD, text, c);
    }
}

/// The prior snapshot belongs to the same buffer until the display is reset.
/// Transport positions drive only the trace, beat lamps, clocks and cursors.
#[derive(Debug)]
pub(crate) struct Screen {
    previous: Option<(Controls, Status)>,
    #[cfg(feature = "browser")]
    dialogs: dialog::Dialogs,
    #[cfg(feature = "browser")]
    page: Option<crate::browser::View>,
    #[cfg(feature = "browser")]
    next: Option<crate::browser::View>,
    #[cfg(feature = "browser")]
    scroll_start: u32,
    #[cfg(feature = "browser")]
    last_metrics: u32,
    #[cfg(feature = "browser")]
    metrics_pending: bool,
    #[cfg(feature = "browser")]
    live: [record::Stamp; 2],
    #[cfg(feature = "browser")]
    previews: [record::CuePreview; 2],
}

impl Screen {
    pub(crate) const fn new() -> Self {
        Self {
            previous: None,
            #[cfg(feature = "browser")]
            dialogs: dialog::Dialogs::new(),
            #[cfg(feature = "browser")]
            page: None,
            #[cfg(feature = "browser")]
            next: None,
            #[cfg(feature = "browser")]
            scroll_start: 0,
            #[cfg(feature = "browser")]
            last_metrics: 0,
            #[cfg(feature = "browser")]
            metrics_pending: false,
            #[cfg(feature = "browser")]
            live: [record::Stamp::EMPTY; 2],
            #[cfg(feature = "browser")]
            previews: [const { record::CuePreview::EMPTY }; 2],
        }
    }

    /// Return the changed waveform, VU, side rail and title rectangles.
    /// An idle deck incurs no transfer unless its controls change.
    pub(crate) fn draw(
        &mut self,
        buffer: &mut [impl Stored; WIDTH * WIDTH],
        controls: &Controls,
        status: Status,
    ) -> [Option<Area>; 6] {
        let mut canvas = Canvas(buffer);
        #[cfg(feature = "led-lab")]
        if controls.lab.open {
            return self.lab(&mut canvas, controls, status);
        } else if self.previous.as_ref().is_some_and(|(c, _)| c.lab.open) {
            self.previous = None;
        }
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
        #[cfg(feature = "browser")]
        if self.dialogs.update(status, controls, self.next.as_ref()) {
            self.previous = None;
        }
        let dirty = self.content(
            &mut canvas,
            controls,
            status,
            #[cfg(feature = "browser")]
            crate::stream::trace,
        );
        #[cfg(feature = "browser")]
        self.dialogs.paint(&mut canvas, &dirty);
        dirty
    }

    fn content(
        &mut self,
        canvas: &mut Canvas<'_, impl Stored>,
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
            if controls.startup.waiting() {
                return self.waiting(canvas, controls, status);
            }
            if old.startup.waiting() {
                self.previous = None;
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
        // FX borrows the two nine-pixel overviews for its EQ row.
        // Keep held lane pixels when the titles change height but the
        // waveform boundary stays put, e.g. moving from GLO to FX.
        let geometry = |c: &Controls| {
            let mix = if c.show_overview() { 56 } else { 38 };
            let strip = match c.bank {
                Bank::Mix => 30,
                Bank::Master => 50,
                Bank::Fx => 50 + panel::EQ_HEIGHT,
            };
            (mix, mix + strip)
        };
        let (mix, top) = geometry(controls);
        let (old_mix, old_top) = geometry(&old);
        let expanded = controls.bank != Bank::Mix;
        let layout = self.previous.is_none() || old_top != top;
        // HOME replaces just the titles and overviews. Rebuilding the lanes
        // here would also discard held peaks while a USB window is missing.
        let header = layout || old_mix != mix || old.diagnostics != controls.diagnostics;
        self.previous = Some((*controls, status));

        if layout {
            canvas.0.fill(BLACK.into());
            canvas.rect(119, top, 2, 240 - top, PLATE);
        }

        // Keep meter and waveform history intact across effect changes.
        let previous_strip = (!layout && old.bank == controls.bank).then_some(&old);
        dirty[1] = if controls.bank == Bank::Master {
            canvas.master_strip(
                mix,
                controls,
                previous_strip,
                [prior.reduction_db, status.reduction_db],
            )
        } else {
            canvas.strip(
                mix,
                controls,
                previous_strip,
                [
                    prior.intervals[usize::from(old.editor.index())],
                    status.intervals[usize::from(controls.editor.index())],
                ],
            )
        };
        if layout || (!expanded && dirty[1].is_some()) || prior.levels != status.levels {
            canvas
                .meters(mix, controls, status.levels)
                .include(&mut dirty[1]);
        }

        let metrics = |s: Status| {
            (
                s.render_us,
                s.xruns,
                s.fps,
                #[cfg(feature = "browser")]
                (s.link, s.rx, s.tx, s.gaps),
                #[cfg(feature = "browser")]
                (
                    s.midi,
                    s.packet_aes,
                    (s.key_fault, s.locked, s.lock_us),
                    s.usb_fault,
                    s.starvation,
                    s.buffer_ms,
                    s.supply_ms,
                    s.trial_ms,
                    (s.ticks / fm1::time::Timers::TICK_HZ),
                    s.sources,
                ),
            )
        };
        if controls.diagnostics {
            let changed = metrics(prior) != metrics(status);
            #[cfg(feature = "browser")]
            let changed = {
                // Buffer levels and BUF can change every frame. Keep sampling
                // them, but give USB time between header transfers. Remember
                // a change even if the next few snapshots are identical.
                self.metrics_pending |= changed;
                let playing = controls
                    .decks
                    .iter()
                    .any(|d| d.usb && (d.playing || d.jog != 0 || d.scrub != 0));
                let urgent = status.link != prior.link
                    || status.packet_aes != prior.packet_aes
                    || status.usb_fault != prior.usb_fault
                    || status.trial_ms != prior.trial_ms
                    || status.key_fault != prior.key_fault;
                let due =
                    status.ticks.wrapping_sub(self.last_metrics) >= fm1::time::Timers::TICK_HZ / 4;
                self.metrics_pending && (!playing || urgent || due)
            };
            if header || changed {
                canvas.diagnostics(mix, status);
                dirty[4] = Some(Area::new(0, 0, 240, mix));
                #[cfg(feature = "browser")]
                {
                    self.last_metrics = status.ticks;
                    self.metrics_pending = false;
                }
            }
        } else if header && !layout {
            // Titles leave black gutters and separators untouched.
            canvas.rect(0, 0, 240, mix, BLACK);
        }

        for i in 0..2 {
            let d = controls.decks[i];
            let previous = old.decks[i];
            let row = status.rows[i];
            let before = prior.rows[i];
            if !controls.diagnostics {
                let y = if i == 0 { 0 } else { mix / 2 };
                #[cfg(feature = "browser")]
                let usb = self
                    .track(i)
                    .map(|track| track.title.as_str())
                    .or(d.usb.then_some("EMPTY"));
                #[cfg(not(feature = "browser"))]
                let usb = None;
                dirty[4 + i] = canvas.header(
                    i,
                    y,
                    usb,
                    (controls, &status),
                    (!header).then_some((&old, &prior)),
                );
                if usb.is_none() && controls.show_overview() {
                    let (start, end) = (wave::cursor(before), wave::cursor(row));
                    if header || start != end {
                        let cursor = canvas.overview(i, y + 18, start, end, header);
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
                let mut trace = if d.loaded() {
                    trace_for(i)
                } else {
                    crate::stream::Trace::EMPTY
                };
                let seeking = d.usb_audio == crate::stream::State::Seeking;
                let state_changed = d.usb_audio != previous.usb_audio;
                let destination = seeking && (state_changed || d.seek != previous.seek);
                let elapsed = if seeking {
                    // Project the request before the first USB turn. A scan
                    // far behind the lane cannot change any visible peaks.
                    let frame = u32::try_from(d.seek).unwrap_or_default();
                    trace.position(frame);
                    let past = 2 * trace.rate() + crate::stream::LIVE_FRAMES;
                    if trace.end < frame.saturating_sub(past) / 64 {
                        trace.end = 0;
                    }
                    frame / trace.rate()
                } else {
                    status.elapsed[i]
                };
                let cues = &controls.cues[i];
                let changed_cues = *cues != old.cues[i];
                let sync_changed = controls.sync_active() != old.sync_active();
                let focus_changed = controls.focus != old.focus;
                let old = self.live[i];
                let spinner = if controls.load_indicator[i] {
                    old.spinner(&trace, track, &d, status.ticks)
                } else {
                    None
                };
                let mut live = old.next(&mut trace, track, &d, status.ticks);
                live.spinner = spinner;
                let redraw = layout
                    || destination
                    || d.cue != previous.cue
                    || old.generation != live.generation;
                // PWAV is a whole-song preview. Never use its presence
                // to suppress sample-clock motion in the detail lane.
                let draw_lane = redraw
                    || changed_cues
                    || old.window != live.window
                    || old.end_frame != live.end_frame;
                if controls.show_overview()
                    && !controls.diagnostics
                    && (header
                        || redraw
                        || old.cursor != live.cursor
                        || (track.overview.is_empty() && old.overview != live.overview))
                {
                    let y = if i == 0 { 0 } else { mix / 2 };
                    let peaks = if track.overview.is_empty() {
                        &trace.overview[..]
                    } else {
                        &track.overview[..]
                    };
                    canvas.usb_overview(y + 18, peaks, live.cursor, track.overview.is_empty());
                    dirty[4 + i] = Some(if dirty[4 + i].is_some() {
                        Area::new(0, y, 240, 28)
                    } else {
                        Area::new(0, y + 18, 240, 10)
                    });
                }
                let rail = layout
                    || focus_changed
                    || old.bpm_tenths != live.bpm_tenths
                    || (old.key != live.key && track.key.is_none());
                let offset = |deck: &Settings, fault: bool| {
                    (deck.key_lock && !fault).then_some(deck.semitones)
                };
                let shift = offset(&d, status.key_fault);
                let rail = rail || shift != offset(&previous, prior.key_fault);
                if rail {
                    canvas.usb_info(i, top, track, live, shift);
                }
                // A detent can change both BPM and percentage. Pausing
                // alone does not require redrawing stationary clocks.
                let pitch = (rail || d.pitch != previous.pitch)
                    .then(|| canvas.pitch(i, record::pitch_y(top), d.pitch));
                let loop_pad = d.loop_pad();
                let clocks = (rail
                    || destination
                    || state_changed
                    || loop_pad != previous.loop_pad()
                    || (loop_pad.is_none() && old.remaining != live.remaining)
                    || (!seeking && prior.elapsed[i] != status.elapsed[i]))
                    .then(|| {
                        canvas.usb_transport(i, d.usb_audio, elapsed, live.remaining, loop_pad)
                    });
                // Frame only the focused rail. The top and bottom gutters
                // stay visible in diagnostics without narrowing the digits.
                if controls.focus == i {
                    let x = [0, 240 - RAIL][i];
                    if rail {
                        canvas.rect(x, top, RAIL, 2, DECK[i]);
                    }
                    if clocks.is_some() {
                        canvas.rect(x, 238, RAIL, 2, DECK[i]);
                    }
                }
                dirty[2 + i] = match (pitch, clocks) {
                    (Some(row), Some(_)) => {
                        let y = if rail { top } else { row.y };
                        Some(Area::new(row.x, y, RAIL, 240 - y))
                    }
                    _ => pitch.or(clocks),
                };
                // If both decks already have the same tempo, syncing
                // changes just two captions. Leave the clocks untouched.
                if rail || sync_changed || old.estimated != live.estimated {
                    canvas
                        .tempo_caption(i, top, live.estimated, controls.sync_active())
                        .include(&mut dirty[2 + i]);
                }
                let mut painted = false;
                if draw_lane {
                    let preview = &mut self.previews[i];
                    if old.generation != live.generation || !d.loaded() {
                        preview.clear();
                    }
                    // A new seek needs its own axis and cue flags even
                    // without peaks. Preserve any matching cue preview.
                    if layout || destination {
                        preview.painted = false;
                    }
                    if canvas.live_lane(i, top, &trace, live.end_frame, cues, preview) {
                        painted = true;
                        preview.painted |= seeking;
                        dirty[0] = Some(if dirty[0].is_some() {
                            Area::new(RAIL, top, 144, 240 - top)
                        } else {
                            Area::new([RAIL, 120][i], top, 72, 240 - top)
                        });
                    }
                }
                // A fresh lane already erased the old dots and may now
                // have peaks there. Otherwise update only this corner.
                if painted {
                    if spinner.is_some() {
                        canvas.spinner(i, top, spinner);
                    }
                } else if spinner != old.spinner {
                    canvas.spinner(i, top, spinner).include(&mut dirty[2 + i]);
                }
                self.live[i] = live;
                continue;
            }
            #[cfg(feature = "browser")]
            if cfg!(target_os = "none") || d.usb {
                if layout {
                    let hint = if expanded { "HOME > SEL" } else { "SEL LOAD" };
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
        } else if header && !controls.diagnostics {
            // Restore both titles and the cleared gaps in a single window.
            dirty[4] = Some(Area::new(0, 0, 240, mix));
            dirty[5] = None;
        }
        dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "browser")]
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
            controls.battery_low = (4..9).contains(&n);
            status.rows = [row, 4095 - row];
            status.levels = [[0, 255], [u8::try_from(n * 16).expect("level"), 53]];
            #[cfg(feature = "browser")]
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
                10 => controls.decks[0].other_amount = 80,
                11 => controls.editor = Route::B,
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

    #[cfg(feature = "browser")]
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
        assert_ne!(frame[85 * WIDTH + 16], MINT);
        status.peer = None;
        status.link = LinkState::Scanning;
        screen.draw(&mut frame, &controls, status);
        assert_ne!(frame[85 * WIDTH + 16], APRICOT);
        status.ticks = 89;
        screen.draw(&mut frame, &controls, status);
        assert_eq!(frame[85 * WIDTH + 16], APRICOT);
        status.rows = [32, 42];
        status.ticks = 250;
        screen.draw(&mut frame, &controls, status);
        assert_eq!(frame[85 * WIDTH + 16], APRICOT);
        status.ticks = 289;
        screen.draw(&mut frame, &controls, status);
        let mut fresh = [Rgb565::BLACK; WIDTH * WIDTH];
        Screen::new().draw(&mut fresh, &controls, status);
        assert!(frame == fresh);
        assert_eq!(screen.draw(&mut frame, &controls, status), [None; 6]);
    }

    #[cfg(feature = "browser")]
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

    #[cfg(feature = "browser")]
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
        assert_eq!(dirty[4], Some(Area::new(145, 5, 18, 7)));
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

    #[cfg(feature = "browser")]
    #[test]
    fn home_replaces_only_the_header_on_stationary_usb_decks() {
        let mut controls = Controls::new();
        let mut page = crate::browser::View::default();
        for (i, slot) in page.loaded.iter_mut().enumerate() {
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = crate::stream::State::Ready;
            *slot = Some(crate::browser::Visual::default());
        }
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut frame = blank();
        let mut draw = |frame: &mut Pixels, controls: &Controls| {
            screen.content(&mut Canvas(frame), controls, Status::default(), |_| {
                crate::stream::Trace::EMPTY
            })
        };
        for (overview, h) in [(true, 56), (false, 38)] {
            controls.overview = overview;
            draw(&mut frame, &controls);
            let normal = frame;
            let top = usize::from(h) * WIDTH;
            for held in [true, false] {
                controls.diagnostics = held;
                let dirty = draw(&mut frame, &controls);
                assert_eq!(dirty[..4], [None; 4]);
                assert_eq!(dirty[4], Some(Area::new(0, 0, 240, h)));
                assert_eq!(dirty[5], None);
                assert!(frame[top..] == normal[top..]);
                assert_eq!(frame[..top] != normal[..top], held);
            }
        }
    }

    #[cfg(feature = "browser")]
    #[test]
    fn home_coalesces_playback_samples_and_flushes_the_last_change_across_wrap() {
        let mut controls = Controls::new();
        assert!(controls.load_usb(0));
        controls.decks[0].usb_audio = crate::stream::State::Ready;
        controls.decks[0].playing = true;
        controls.diagnostics = true;
        let mut screen = Screen::new();
        let mut frame = blank();
        let mut status = Status {
            ticks: u32::MAX - 12,
            ..Status::default()
        };
        screen.draw(&mut frame, &controls, status);
        let initial = frame;
        for _ in 0..24 {
            status.ticks = status.ticks.wrapping_add(1);
            status.starvation += 1;
            assert_eq!(screen.draw(&mut frame, &controls, status)[4], None);
        }
        assert!(frame == initial);
        // No new sample arrives on the due frame. The pending one still paints.
        status.ticks += 1;
        assert!(screen.draw(&mut frame, &controls, status)[4].is_some());
        let mut fresh = blank();
        Screen::new().draw(&mut fresh, &controls, status);
        assert!(frame == fresh && frame != initial);
        status.ticks += 25;
        assert_eq!(screen.draw(&mut frame, &controls, status)[4], None);
        status.buffer_ms = [50, 61];
        assert!(screen.draw(&mut frame, &controls, status)[4].is_some());
        status.buffer_ms = [44, 55];
        assert_eq!(screen.draw(&mut frame, &controls, status)[4], None);
        status.usb_fault[0] = b'!';
        assert!(screen.draw(&mut frame, &controls, status)[4].is_some());
        status.packet_aes = crate::radio::PacketAes::Fault;
        assert!(screen.draw(&mut frame, &controls, status)[4].is_some());
        controls.decks[0].playing = false;
        controls.decks[0].jog = -10;
        status.starvation += 1;
        assert_eq!(screen.draw(&mut frame, &controls, status)[4], None);
        controls.decks[0].jog = 0;
        assert!(screen.draw(&mut frame, &controls, status)[4].is_some());
    }

    #[cfg(feature = "browser")]
    #[test]
    fn last_load_on_home_respects_both_header_heights() {
        let mut ctl = Controls::new();
        ctl.diagnostics = true;
        let mut status = Status::default();
        for (overview, height, step) in [(true, 56, 11), (false, 38, 7)] {
            ctl.overview = overview;
            let mut screen = Screen::new();
            let mut frame = blank();
            screen.draw(&mut frame, &ctl, status);
            let old = frame;
            status.trial_ms = Some([679, 688]);
            let dirty = screen.draw(&mut frame, &ctl, status);
            assert_eq!(dirty[4], Some(Area::new(0, 0, 240, height)));
            let row = (1 + 2 * step) * WIDTH..(1 + 3 * step) * WIDTH;
            assert!(frame[row.clone()].contains(&APRICOT));
            let first = frame;
            status.trial_ms = Some([u16::MAX; 2]);
            screen.draw(&mut frame, &ctl, status);
            assert_ne!(frame[row.clone()], first[row.clone()]);
            assert_eq!(frame[..row.start], first[..row.start]);
            assert_eq!(frame[row.end..], first[row.end..]);
            status.trial_ms = None;
            screen.draw(&mut frame, &ctl, status);
            assert!(frame == old);
        }
    }

    #[test]
    fn audio_warning_matches_the_fm1_deadline_window_even_across_wrap() {
        let mut s = Status {
            ticks: u32::MAX - 10,
            ..Default::default()
        };
        let amber = Some(AMBER);
        s.refill(false, None, s.ticks);
        assert_eq!(panel::lights(&s)[1], amber);
        s.ticks = 10;
        s.refill(true, None, s.ticks);
        assert_eq!(s.xruns, 2);
        assert_eq!(panel::lights(&s)[1], Some(RED));
        s.ticks = 110;
        assert_eq!(panel::lights(&s)[1], None);
        s.refill(true, Some(&Status::default()), s.ticks);
        assert_eq!(s.xruns, 3);
        assert_eq!(panel::lights(&s)[1], amber);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn two_starved_decks_warn_once_per_block_even_without_a_dac_miss() {
        let mut s = Status::default();
        let empty = Status {
            starvation: 2,
            ..Default::default()
        };
        s.refill(false, Some(&empty), 0);
        assert_eq!((s.xruns, s.starvation), (0, 2));
        assert_eq!(panel::lights(&s)[1], Some(AMBER));

        // Several 128-frame blocks fit in the same 10 ms tick.
        s.refill(false, Some(&Status::default()), 0);
        assert_eq!(panel::lights(&s)[1], Some(AMBER));
        s.refill(false, Some(&empty), 0);
        assert_eq!((s.xruns, s.starvation), (0, 4));
        assert_eq!(panel::lights(&s)[1], Some(RED));

        s.ticks = 100;
        assert_eq!(panel::lights(&s)[1], None);
        s.refill(true, Some(&empty), s.ticks);
        assert_eq!((s.xruns, s.starvation), (1, 6));
        assert_eq!(panel::lights(&s)[1], Some(AMBER));
        s.refill(false, None, s.ticks);
        assert_eq!((s.xruns, s.starvation), (2, 6));
        assert_eq!(panel::lights(&s)[1], Some(RED));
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
        for bank in [Bank::Mix, Bank::Fx, Bank::Master] {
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
