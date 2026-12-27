//! Silver 303 faceplate with stock dials above the modified-voice controls.

use super::reveal::{self, Strip};
use super::{lettering, mixer::Band, selector::Selector, style::TB303};
use crate::{
    bass::{Control, Controls, Knob, presets::PRESETS},
    firmware::{Labels, Motion},
    instrument::Voice,
    panel::Channel,
    sequencer::pattern::Automation,
};
use core::{fmt::Write, str};
use fm1_graphics::Rgb565;
use fm1_graphics::embedded_graphics::{
    Drawable,
    pixelcolor::{IntoStorage, raw::ToBytes},
    prelude::{Point, Primitive, Size},
    primitives::{Line, PrimitiveStyle, Rectangle},
    text::Alignment,
};
use fm1_rticx::bsp::display::{Error, SIZE};
use heapless::String;
use wavegraph_303::ui::encoder::{self, CELL_HEIGHT, CELL_WIDTH, DRIVE_WIDTH};
use wavegraph_core::Preset as _;
use wavegraph_ui::{
    DialColors, Paint,
    embedded::{
        Embedded, rgb565,
        tb303::{DIAL, GRAPHITE, IVORY, LAMP, OXIDE, SHADOW},
    },
};

const KNOB_ROW: u16 = 32;
const EXTRA_ROW: u16 = KNOB_ROW + CELL_HEIGHT + 1;
pub(super) const SCOPE_TOP: u16 = EXTRA_ROW + CELL_HEIGHT + 1;
// Leave a silver margin for the overload dot and battery.
const DISPLAY_X: u16 = 79;
const DISPLAY_WIDTH: u16 = 146;
const DISPLAY_HEADING: u16 = 64;

const LABEL_TOP: u16 = 21;
const MUFFLER_X: u16 = CELL_WIDTH + DRIVE_WIDTH;
const MUFFLER_WIDTH: u16 = 44;
const LEGEND_X: u16 = MUFFLER_X + MUFFLER_WIDTH;

pub(super) const HOUSING: Rgb565 = rgb565(0xC8C8C7);
const ENCODER_PLATE: Rgb565 = rgb565(0x959899);
const LEGEND_RAIL: Rgb565 = rgb565(0x323536);
const RAIL_INK: Rgb565 = rgb565(0xF3F3F3);
const SEAM: Rgb565 = rgb565(0x73797B);
const PLATE_LIP: Rgb565 = rgb565(0xB5BABA);
const LOWER_PLATE: Rgb565 = rgb565(0xD7D9D8);

#[derive(Clone, Copy, Eq, PartialEq)]
struct Status {
    channel: Channel,
    voice: Voice,
    voice_tap: bool,
    half_gain: bool,
    transport: &'static str,
}

impl Status {
    fn draw(self, band: &mut Band<'_>, ink: Rgb565) {
        let mut status = String::<16>::new();
        write!(status.as_mut_view(), "{} ", self.channel.short_label())
            .expect("four channel labels");
        if let Some(note) = self.voice.gate.note {
            write!(
                status.as_mut_view(),
                "{} V{}",
                ascii(&self.voice.note_name()),
                note.velocity
            )
            .expect("channel, MIDI note and velocity fit 16 bytes");
        } else {
            write!(
                status.as_mut_view(),
                "{} {}",
                if self.voice_tap {
                    "SRC"
                } else if self.half_gain {
                    "1/2"
                } else {
                    "DAC"
                },
                self.transport,
            )
            .expect("channel, scope tap and transport fit 16 bytes");
        }
        band.label(
            &status,
            Point::new(i32::from(DISPLAY_WIDTH - DISPLAY_HEADING) - 3, 0),
            Alignment::Right,
            ink,
        );
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Snapshot {
    controls: Controls,
    selected: Option<Control>,
    preset: u8,
    status: Status,
    automation: Option<Automation>,
}

#[derive(Eq, PartialEq)]
struct DialState {
    indication: encoder::Indication,
    selected: bool,
}

#[derive(Eq, PartialEq)]
struct WaveSwitch {
    square: bool,
    selected: bool,
    marker: Option<bool>,
}

impl Snapshot {
    fn readout_changed(self, previous: Self) -> bool {
        self.selected != previous.selected
            || match self.selected {
                None => self.preset != previous.preset,
                Some(Control::Muffler) => self.controls.muffler != previous.controls.muffler,
                Some(Control::Waveform) => {
                    self.status.voice.waveform != previous.status.voice.waveform
                }
                Some(Control::Knob(knob)) => {
                    self.controls.detent(knob) != previous.controls.detent(knob)
                }
            }
    }

    fn dial(self, knob: Knob) -> DialState {
        let automation = self.automation.and_then(|a| a.get(knob.parameter().cc()));
        DialState {
            indication: knob.indication(self.controls.position(knob), automation),
            selected: self.selected == Some(Control::Knob(knob)),
        }
    }

    fn wave_switch(self) -> WaveSwitch {
        WaveSwitch {
            square: self.status.voice.waveform != 0,
            selected: self.selected == Some(Control::Waveform),
            marker: self
                .automation
                .and_then(|a| a.get(crate::bass::CC_WAVE))
                .map(|value| value >= 64),
        }
    }
}

impl WaveSwitch {
    fn draw(&self, band: &mut Band<'_>, selector: &Selector) {
        let shade = |c| selector.shade(c);
        let ink = if self.selected {
            TB303.selected.ink
        } else {
            GRAPHITE
        };
        // Bold the waveform at the actuator, independently of SELECT focus.
        let mut symbol = |active, points: &[(i32, i32)]| {
            let stroke = PrimitiveStyle::with_stroke(shade(ink), if active { 2 } else { 1 });
            for &[from, to] in points.array_windows() {
                Line::new(from.into(), to.into())
                    .into_styled(stroke)
                    .draw(band)
                    .expect("infallible strip");
            }
        };
        symbol(!self.square, &[(4, 8), (19, 2), (19, 8)]);
        symbol(
            self.square,
            &[(58, 8), (62, 8), (62, 2), (70, 2), (70, 8), (74, 8)],
        );
        slider(
            band,
            selector,
            Point::new(24, 1),
            16,
            if self.square { 16 } else { 0 },
        );
        // The actuator retains the panel choice; a witness mark follows clip automation.
        if let Some(square) = self.marker {
            band.rect(
                Point::new(if square { 46 } else { 30 }, 0),
                Size::new(3, 2),
                shade(if self.selected { ink } else { OXIDE }),
            );
        }
    }
}

// One recessed slot and ivory actuator for both physical switches.
fn slider(band: &mut Band<'_>, selector: &Selector, at: Point, travel: u16, offset: u16) {
    let shade = selector.shader();
    let width = u32::from(travel) + 14;
    band.rect(at, Size::new(width, 9), shade(SHADOW));
    band.rect(
        at + Point::new(1, 1),
        Size::new(width - 2, 7),
        shade(GRAPHITE),
    );
    band.rect(at + Point::new(1, 8), Size::new(width - 1, 1), shade(IVORY));
    let thumb = at + Point::new(i32::from(offset) + 2, 1);
    band.rect(thumb + Point::new(1, 1), Size::new(10, 7), shade(SHADOW));
    band.rect(thumb, Size::new(10, 7), shade(IVORY));
    for groove in [3, 6] {
        band.rect(
            thumb + Point::new(groove, 1),
            Size::new(1, 5),
            shade(GRAPHITE),
        );
    }
}

fn muffler_switch(band: &mut Band<'_>, selector: &Selector, state: Snapshot) {
    let ink = selector.shade(if state.selected == Some(Control::Muffler) {
        TB303.selected.ink
    } else {
        GRAPHITE
    });
    for (x, label) in [(9, "OFF"), (22, "1"), (35, "2")] {
        band.label(label, Point::new(x, 0), Alignment::Center, ink);
    }
    slider(
        band,
        selector,
        Point::new(4, 10),
        22,
        11 * state.controls.muffler as u16,
    );
    band.label("MUFFLER", Point::new(22, 21), Alignment::Center, ink);
}

impl DialState {
    fn draw(
        &self,
        band: &mut Band<'_>,
        selector: &Selector,
        knob: Knob,
        center: Point,
        encoder: Option<usize>,
    ) {
        let shade = selector.shader();
        if let Some(index) = encoder {
            // Each dirty tile restores its piece of one plate, including the two outside edges.
            let w = u32::from(CELL_WIDTH);
            let h = u32::from(CELL_HEIGHT);
            band.rect(
                Point::new(0, i32::from(LABEL_TOP)),
                Size::new(w, h - u32::from(LABEL_TOP)),
                shade(LEGEND_RAIL),
            );
            band.rect(Point::zero(), Size::new(w, 1), shade(SEAM));
            band.rect(
                Point::new(0, i32::from(CELL_HEIGHT - 1)),
                Size::new(w, 1),
                shade(PLATE_LIP),
            );
            if index == 0 {
                band.rect(Point::zero(), Size::new(1, h), shade(SEAM));
            } else if index + 1 == Knob::direct().len() {
                band.rect(
                    Point::new(i32::from(CELL_WIDTH - 1), 1),
                    Size::new(1, h - 1),
                    shade(PLATE_LIP),
                );
            }
        }
        let [legend, tick, mark] = if self.selected {
            [TB303.selected.ink; 3]
        } else {
            [GRAPHITE, DIAL.tick, OXIDE]
        };
        let dial = self.indication.dial(
            center.into(),
            DialColors {
                shadow: shade(DIAL.shadow),
                skirt: shade(DIAL.skirt),
                bevel: shade(DIAL.bevel),
                cap: shade(DIAL.cap),
                tick: shade(tick),
                pointer: shade(DIAL.pointer),
            },
        );
        let mut painter = Embedded::new(band);
        dial.paint(&mut painter).expect("infallible strip");
        if let Some(index) = encoder {
            painter.target_mut().label(
                ["1", "2", "3", "4"][index],
                Point::new(3, 4),
                Alignment::Left,
                shade(legend),
            );
        }
        // The cap shows the stored setting. The witness mark follows the sequencer.
        if let Some(marker) = self.indication.marker {
            dial.paint_marker(&mut painter, marker, shade(mark))
                .expect("infallible strip");
        }
        band.label(
            match knob {
                Knob::Resonance => "RESO",
                _ => ascii(knob.name()),
            },
            Point::new(center.x, i32::from(LABEL_TOP)),
            Alignment::Center,
            shade(if encoder.is_some() { RAIL_INK } else { legend }),
        );
    }
}

#[derive(Default)]
pub(super) struct Panel {
    previous: Option<Snapshot>,
}

/// The same controls feed two destinations. During boot each widget
/// contributes its visible rows to the outgoing strip. Later changes
/// send only the dirty rectangle through the regular viewport.
struct Canvas<'a, 'lcd> {
    lcd: &'a mut super::PanelDisplay<'lcd>,
    pixels: &'a mut [[u8; 2]],
    strip: Option<Strip<'a>>,
}

impl Canvas<'_, '_> {
    async fn fill(&mut self, area: (u16, u16, u16, u16), ink: Rgb565) -> Result<(), Error> {
        if let Some(strip) = &mut self.strip {
            strip.layer(area, self.pixels, |pixels, _, _| {
                pixels.fill(ink.to_be_bytes());
            });
            Ok(())
        } else {
            let (x, y, w, h) = area;
            self.lcd.fill_rect(x, y, w, h, ink.into_storage()).await
        }
    }

    // An incremental pointer patch and the two halves of the numeric
    // display already start partway into their artwork. Add the strip's
    // clipping offset to that origin before rasterizing in local coordinates.
    async fn tile(
        &mut self,
        area: (u16, u16, u16, u16),
        (dx, dy): (u16, u16),
        fill: Rgb565,
        draw: &dyn Fn(&mut Band<'_>),
    ) -> Result<(), Error> {
        let (x, y, w, h) = area;
        if let Some(strip) = &mut self.strip {
            strip.layer(area, self.pixels, |pixels, skip, rows| {
                let top = dy.saturating_add(skip);
                let mut band = Band::new(pixels, dx, top, w, rows, fill).with_panel_type(true);
                draw(&mut band);
            });
            Ok(())
        } else {
            let mut band = Band::new(self.pixels, dx, dy, w, h, fill).with_panel_type(true);
            draw(&mut band);
            self.lcd.write_rect(x, y, w, h, band.pixels).await
        }
    }
}

impl Snapshot {
    fn new(labels: &Labels, motion: &Motion) -> Self {
        Self {
            controls: labels.bass,
            selected: labels.bass_control,
            preset: labels.bass_preset,
            status: Status {
                channel: labels.channel,
                voice: labels.voice,
                voice_tap: labels.voice_tap,
                half_gain: labels.half_gain,
                transport: super::transport_status(labels),
            },
            automation: motion
                .bass_automation
                .filter(|(channel, _)| *channel == labels.channel)
                .map(|(_, values)| values),
        }
    }
}

impl Panel {
    pub(super) async fn reveal(
        &mut self,
        lcd: &mut super::PanelDisplay<'_>,
        pixels: &mut [[u8; 2]],
        selector: &Selector,
        labels: &Labels,
        motion: &Motion,
    ) -> Result<(), Error> {
        let state = Snapshot::new(labels, motion);
        // Keep one snapshot across all transfers. Panel changes arriving
        // during the reveal will be compared with it on the next wake.
        for area in reveal::strips(SCOPE_TOP, pixels.len()) {
            let (strip, scratch) = Strip::begin(area, pixels, HOUSING.to_be_bytes());
            let mut canvas = Canvas {
                lcd: &mut *lcd,
                pixels: scratch,
                strip: Some(strip),
            };
            canvas.paint(selector, state, None).await?;
            let strip = canvas.strip.expect("composing the first faceplate");
            let y = u16::try_from(area.y).expect("LCD row");
            let h = u16::try_from(area.height).expect("strip height");
            canvas.lcd.write_rect(0, y, SIZE, h, strip.pixels).await?;
        }
        lcd.flush().await?;
        self.previous = Some(state);
        Ok(())
    }

    pub(super) async fn paint(
        &mut self,
        lcd: &mut super::PanelDisplay<'_>,
        pixels: &mut [[u8; 2]],
        selector: &Selector,
        labels: &Labels,
        motion: &Motion,
        entering: bool,
    ) -> Result<(), Error> {
        let state = Snapshot::new(labels, motion);
        let old = self.previous.filter(|_| !entering);
        if old == Some(state) {
            return Ok(());
        }
        let mut canvas = Canvas {
            lcd,
            pixels,
            strip: None,
        };
        canvas.paint(selector, state, old).await?;
        canvas.lcd.flush().await?;
        self.previous = Some(state);
        Ok(())
    }
}

impl Canvas<'_, '_> {
    async fn paint(
        &mut self,
        selector: &Selector,
        state: Snapshot,
        old: Option<Snapshot>,
    ) -> Result<(), Error> {
        let shade = selector.shader();
        let paper = shade(HOUSING);
        let lower = shade(LOWER_PLATE);
        let glass = shade(GRAPHITE);
        if old.is_none() {
            // Printed seams lie between control tiles. Only the uncovered end of
            // the lower plate needs its own fill behind the Bass Line lettering.
            for (x, y, w, h, finish) in [
                (DISPLAY_X - 1, 0, DISPLAY_WIDTH + 2, 30, SHADOW),
                (0, EXTRA_ROW - 1, SIZE, 1, SEAM),
                (LEGEND_X, EXTRA_ROW, SIZE - LEGEND_X, 1, IVORY),
                (
                    LEGEND_X,
                    EXTRA_ROW + 1,
                    SIZE - LEGEND_X,
                    CELL_HEIGHT - 1,
                    LOWER_PLATE,
                ),
                (0, SCOPE_TOP - 1, SIZE, 1, TB303.muted),
            ] {
                self.fill((x, y, w, h), shade(finish)).await?;
            }
            self.tile((0, 0, 78, 20), (0, 0), paper, &|band| {
                wordmark(band, selector);
            })
            .await?;
            self.tile((145, EXTRA_ROW + 6, 90, 18), (0, 0), lower, &|band| {
                band.mask(Point::zero(), lettering::BASS_LINE, 0, [glass; 2]);
                band.overlay_at(selector, 145, EXTRA_ROW + 6);
            })
            .await?;
        }
        let editing = state.selected.is_some();
        if old.is_some_and(|s| s.selected.is_some()) != editing {
            let y = SCOPE_TOP - 10;
            // Leave the scope divider on the last row of the faceplate.
            self.tile((145, y, 90, 9), (0, 0), lower, &|band| {
                if editing {
                    band.label(
                        "ALG SET / HOME",
                        Point::new(45, 0),
                        Alignment::Center,
                        glass,
                    );
                }
                band.overlay_at(selector, 145, y);
            })
            .await?;
        }
        // The heading starts at row 1 and the last value row is 27.
        if self.strip.as_ref().is_none_or(|rows| rows.overlaps(1, 27))
            && old.is_none_or(|s| state.readout_changed(s))
        {
            let mut text = String::new();
            let (heading, value) = readout(state, &mut text);
            let area = (DISPLAY_X, 1, DISPLAY_HEADING, 11);
            self.tile(area, (0, 0), glass, &|band| {
                band.label(
                    heading,
                    Point::new(3, 1),
                    Alignment::Left,
                    selector.shade(IVORY),
                );
            })
            .await?;
            // Both halves of the value use the same glyph origin.
            for dy in [0, 8] {
                let area = (DISPLAY_X, 12 + dy, DISPLAY_WIDTH, 8);
                self.tile(area, (0, dy), glass, &|band| {
                    band.panel_text(
                        value,
                        Point::new(2, 0),
                        Alignment::Left,
                        selector.shade(LAMP),
                        lettering::GRID,
                    );
                })
                .await?;
            }
        }
        if old.is_none_or(|s| s.status != state.status) {
            let width = DISPLAY_WIDTH - DISPLAY_HEADING;
            let area = (DISPLAY_X + DISPLAY_HEADING, 1, width, 11);
            self.tile(area, (0, 0), glass, &|band| {
                state.status.draw(band, selector.shade(IVORY));
            })
            .await?;
        }
        let switch = state.wave_switch();
        if old.is_none_or(|s| s.wave_switch() != switch) {
            let fill = if switch.selected {
                selector.shade(TB303.selected.fill)
            } else {
                paper
            };
            self.tile((0, 21, 78, 11), (0, 0), fill, &|band| {
                switch.draw(band, selector);
            })
            .await?;
        }
        let selected = state.selected == Some(Control::Muffler);
        if old.is_none_or(|s| {
            (s.selected == Some(Control::Muffler)) != selected
                || s.controls.muffler != state.controls.muffler
        }) {
            let fill = if selected {
                selector.shade(TB303.selected.fill)
            } else {
                lower
            };
            let area = (MUFFLER_X, EXTRA_ROW, MUFFLER_WIDTH, CELL_HEIGHT);
            self.tile(area, (0, 0), fill, &|band| {
                band.rect(
                    Point::zero(),
                    Size::new(u32::from(MUFFLER_WIDTH), 1),
                    shade(IVORY),
                );
                muffler_switch(band, selector, state);
                band.overlay_at(selector, MUFFLER_X, EXTRA_ROW);
            })
            .await?;
        }
        for cell in encoder::cells() {
            let y = KNOB_ROW + cell.y;
            if let Some(strip) = &self.strip
                && !strip.overlaps(y, CELL_HEIGHT)
            {
                continue;
            }
            let knob = cell.knob;
            let dial = state.dial(knob);
            let previous = old.map(|s| s.dial(knob));
            if previous.as_ref() == Some(&dial) {
                continue;
            }
            let x = cell.x;
            let width = cell.width;
            let center = cell.center().into();
            // A moving sequencer marker only damages its old and new footprints.
            // Draw the final dial clipped to that area to restore the underlying bevel and ticks.
            let area = if let Some(previous) = previous
                && previous.indication.pointer == dial.indication.pointer
                && previous.selected == dial.selected
                && let (Some(a), Some(b)) = (previous.indication.marker, dial.indication.marker)
            {
                let (a, b) = (Point::from(a), Point::from(b));
                Rectangle::with_corners(
                    center + a.component_min(b),
                    center + a.component_max(b) + Point::new(2, 2),
                )
            } else {
                Rectangle::new(
                    Point::zero(),
                    Size::new(u32::from(width), u32::from(CELL_HEIGHT)),
                )
            };
            let dx = area.top_left.x as u16;
            let dy = area.top_left.y as u16;
            let w = area.size.width as u16;
            let h = area.size.height as u16;
            let encoder = cell.encoder;
            let fill = if dial.selected {
                selector.shade(TB303.selected.fill)
            } else if encoder.is_some() {
                shade(ENCODER_PLATE)
            } else if y == EXTRA_ROW {
                lower
            } else {
                paper
            };
            let area = (x + dx, y + dy, w, h);
            self.tile(area, (dx, dy), fill, &|band| {
                if y == EXTRA_ROW {
                    band.rect(Point::zero(), Size::new(u32::from(width), 1), shade(IVORY));
                }
                dial.draw(band, selector, knob, center, encoder);
                band.overlay_at(selector, x + dx, y + dy);
            })
            .await?;
        }
        Ok(())
    }
}

fn ascii(bytes: &[u8]) -> &str {
    str::from_utf8(bytes.trim_ascii_end()).expect("ASCII panel text")
}

fn readout(state: Snapshot, text: &mut String<16>) -> (&str, &str) {
    let text = text.as_mut_view();
    match state.selected {
        None => {
            write!(
                text,
                "ALG {}/{}",
                u16::from(state.preset) + 1,
                PRESETS.len()
            )
            .expect("small preset bank");
            (
                text.as_str(),
                PRESETS[usize::from(state.preset)].program.name(),
            )
        }
        Some(Control::Waveform) => (
            "WAVEFORM",
            if state.status.voice.waveform == 0 {
                "SAW"
            } else {
                "SQUARE"
            },
        ),
        Some(Control::Muffler) => ("MUFFLER", state.controls.muffler_label()),
        Some(Control::Knob(knob)) => {
            let (name, value, units) = state.controls.readout(knob);
            if knob == Knob::Tuning {
                write!(text, "{value:+}")
            } else {
                write!(text, "{value}")
            }
            .expect("panel value fits 16 bytes");
            write!(text, " {}", ascii(units)).expect("panel value and units fit 16 bytes");
            (ascii(name), text.as_str())
        }
    }
}

fn wordmark(band: &mut Band<'_>, selector: &Selector) {
    band.mask(
        Point::zero(),
        lettering::BASS,
        0,
        [selector.shade(GRAPHITE); 2],
    );
}
