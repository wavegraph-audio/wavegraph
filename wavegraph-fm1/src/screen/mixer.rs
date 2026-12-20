//! Four horizontal strips. Only changed strips and meter rectangles go to the LCD.

use super::{BAND, PanelColors, Selector, WIDTH, selector};
use crate::assets::fonts::{FONT_6X10, FONT_7X13_BOLD};
use crate::{
    firmware::Labels,
    mixer::{MAX_LEVEL, SEGMENTS, Strip, UNITY},
    panel::{CHANNELS, Channel, PresetRole, View},
    scope::Window,
};
use core::{convert::Infallible, str};
use fm1_graphics::Rgb565;
use fm1_graphics::embedded_graphics::{
    Drawable, Pixel,
    draw_target::DrawTarget,
    geometry::OriginDimensions,
    pixelcolor::raw::ToBytes,
    prelude::{Point, Primitive, Size},
    primitives::{Circle, Line, PrimitiveStyle, PrimitiveStyleBuilder, Rectangle},
    text::Alignment,
};
use fm1_rticx::bsp::display::{Error, SIZE};
use micromath::F32Ext;
use wavegraph_ui::{dial_pointer, embedded::rgb565, palette::rack};

pub(super) const BACKGROUND: Rgb565 = rgb565(rack::BACK);
pub(super) const LABEL: Rgb565 = rgb565(rack::MUTED);

/// Colors shared by the channel and master rack drawing primitives.
#[derive(Clone, Copy)]
pub(super) struct RackColors {
    pub surface: Rgb565,
    pub label: Rgb565,
    pub ink: Rgb565,
    pub accent: Rgb565,
}

impl RackColors {
    /// GLO's mixer and master rack share one palette across all channels.
    pub const GLOBAL: Self = Self::row(false, rgb565(rack::LEVEL));

    pub const fn row(selected: bool, accent: Rgb565) -> Self {
        Self {
            surface: if selected {
                rgb565(rack::SELECTED_PLATE)
            } else {
                rgb565(rack::PLATE)
            },
            label: if selected { rgb565(rack::TEXT) } else { LABEL },
            ink: rgb565(rack::TEXT),
            accent,
        }
    }
}

const TOP: u16 = 23;
const STRIP_HEIGHT: u16 = 48;
const METER_X: u16 = 10;
const METER_Y: u16 = 20;
const METER_WIDTH: u16 = 142;
const METER_HEIGHT: u16 = 6;
const CENTERS: [i32; 2] = [178, 210];

#[derive(Clone, Copy, Eq, PartialEq)]
struct ChannelStrip {
    part: crate::instrument::Part,
    controls: Strip,
    pattern_enabled: bool,
    soloed: bool,
    focused: bool,
    selected: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum MixerMode {
    Overview,
    Strip(Channel),
    Assign(Channel),
    Quick,
}

impl MixerMode {
    fn title(self) -> &'static str {
        match self {
            Self::Quick => "GLO / LIVE MIX",
            Self::Overview => "GLO / LEVELS",
            Self::Strip(ch) => [
                "CH 1 / STRIP",
                "CH 2 / STRIP",
                "CH 3 / STRIP",
                "CH 4 / STRIP",
            ][ch.index()],
            Self::Assign(ch) => [
                "CH 1 / ASSIGN",
                "CH 2 / ASSIGN",
                "CH 3 / ASSIGN",
                "CH 4 / ASSIGN",
            ][ch.index()],
        }
    }

    fn hints(self) -> [&'static str; 2] {
        match self {
            Self::Overview => [
                "K1-4 LEVELS   PRESETS CHANNEL",
                "SELECT STRIP  SEL ON/OFF  HOLD SEL SOLO",
            ],
            Self::Strip(_) => [
                "K1 LEVEL  K2 REVERB  K3 DELAY",
                "PRESETS CH   HOLD EDIT ASSIGN   HOME <",
            ],
            Self::Assign(_) => [
                "PRESETS INSTRUMENT   PAUSE TO AUDITION",
                "RELEASE EDIT TO KEEP",
            ],
            Self::Quick => [
                "K1-4 LEVELS   WHITE 1-4 MUTE",
                "HOLD SEL SOLO   RELEASE GLO TO RETURN",
            ],
        }
    }
}

#[derive(Default)]
pub(super) struct Surface {
    strips: Option<[ChannelStrip; CHANNELS]>,
    peaks: [u8; CHANNELS],
    mode: Option<MixerMode>,
    swap_phase: usize,
}

impl Surface {
    pub(super) fn reset(&mut self) {
        self.strips = None;
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Mixer bands, strips and the footer are bounded by the display dimensions"
    )]
    pub(super) async fn paint(
        &mut self,
        lcd: &mut super::PanelDisplay<'_>,
        pixels: &mut [[u8; 2]; BAND * WIDTH],
        selector: &mut Selector,
        labels: &Labels,
        peaks: [u8; CHANNELS],
    ) -> Result<(), Error> {
        let editing = labels.view == View::Channel;
        let mode = if labels.quick_mix {
            MixerMode::Quick
        } else if matches!(labels.preset_role, PresetRole::Audition(_)) {
            MixerMode::Assign(labels.channel)
        } else if editing {
            MixerMode::Strip(labels.channel)
        } else {
            MixerMode::Overview
        };
        let mode_changed = self.strips.is_none() || self.mode != Some(mode);
        if mode_changed {
            for y in (0..TOP).step_by(BAND) {
                let mut band =
                    Band::new(pixels, 0, y, SIZE, (TOP - y).min(BAND as u16), BACKGROUND);
                band.title(mode.title(), Point::new(8, 5), rgb565(rack::TEXT));
                let sends = if matches!(mode, MixerMode::Strip(_)) {
                    ["2 REV", "3 DLY"]
                } else {
                    ["REV", "DLY"]
                };
                for ((x, label), accent) in CENTERS
                    .into_iter()
                    .zip(sends)
                    .zip([rack::REVERB, rack::DELAY])
                {
                    band.label(label, Point::new(x, 9), Alignment::Center, rgb565(accent));
                }
                band.compose(selector);
                lcd.write_rect(0, y, SIZE, band.height, band.pixels).await?;
            }
        }
        let strips = core::array::from_fn(|i| ChannelStrip {
            part: labels.assignments[i],
            controls: labels.mixer.0[i],
            pattern_enabled: labels.seq.enabled[i],
            soloed: labels.solo == Some(Channel::ALL[i]),
            focused: labels.channel.index() == i,
            selected: editing && labels.channel.index() == i,
        });
        for (i, strip) in strips.into_iter().enumerate() {
            let y = TOP + STRIP_HEIGHT * i as u16;
            if self.strips.is_none_or(|previous| previous[i] != strip) {
                for row in (y..y + STRIP_HEIGHT).step_by(BAND) {
                    let mut band = Band::new(pixels, 0, row, SIZE, BAND as u16, BACKGROUND);
                    band.strip(i, y, strip, peaks[i]);
                    band.compose(selector);
                    lcd.write_rect(0, row, SIZE, BAND as u16, band.pixels)
                        .await?;
                }
            } else if peaks[i] != self.peaks[i] {
                let mut band = Band::new(
                    pixels,
                    METER_X,
                    y + METER_Y,
                    METER_WIDTH,
                    METER_HEIGHT,
                    strip.colors().surface,
                );
                band.meter(y, peaks[i]);
                band.compose(selector);
                lcd.write_rect(METER_X, y + METER_Y, METER_WIDTH, METER_HEIGHT, band.pixels)
                    .await?;
            }
        }
        if mode_changed {
            let footer = TOP + STRIP_HEIGHT * CHANNELS as u16;
            for y in (footer..SIZE).step_by(BAND) {
                let mut band =
                    Band::new(pixels, 0, y, SIZE, (SIZE - y).min(BAND as u16), BACKGROUND);
                let [top, bottom] = mode.hints();
                for (hint, at) in [(top, 216), (bottom, 228)] {
                    band.label(
                        hint,
                        Point::new(i32::from(SIZE / 2), at),
                        Alignment::Center,
                        LABEL,
                    );
                }
                band.compose(selector);
                lcd.write_rect(0, y, SIZE, band.height, band.pixels).await?;
            }
        }
        // The three-pixel gutters enclose the edited strip without covering
        // its fader, meters, or status. A full strip repaint can touch a
        // gutter, while a meter update alone leaves the outline intact.
        let phase = match mode {
            MixerMode::Assign(ch) => {
                let phase = super::outline::phase(fm1_rticx::bsp::time::ticks());
                let changed =
                    mode_changed || self.strips != Some(strips) || self.swap_phase != phase;
                self.swap_phase = phase;
                changed.then_some((ch, Some(phase)))
            }
            _ => match self.mode {
                Some(MixerMode::Assign(ch)) => Some((ch, None)),
                _ => None,
            },
        };
        if let Some((ch, phase)) = phase {
            let top = usize::from(TOP) + usize::from(STRIP_HEIGHT) * ch.index();
            let edge = super::outline::EDGE;
            let bounds = Window::new(
                1,
                top - edge,
                WIDTH - edge,
                usize::from(STRIP_HEIGHT) + edge,
            );
            super::badge::outline(lcd, pixels, bounds, selector, phase).await?;
        }
        lcd.flush().await?;
        self.strips = Some(strips);
        self.peaks = peaks;
        self.mode = Some(mode);
        Ok(())
    }
}

impl ChannelStrip {
    fn colors(self) -> RackColors {
        RackColors::row(self.selected, rgb565(rack::LEVEL))
    }
}

pub(super) struct Band<'a> {
    pub(super) pixels: &'a mut [[u8; 2]],
    panel_type: bool,
    x: u16,
    y: u16,
    width: u16,
    height: u16,
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "All coordinates and pixel indexes are bounded by the 240 px panel"
)]
impl<'a> Band<'a> {
    // Share the pixel fill and bounds check across the LCD pages.
    #[inline(never)]
    pub(super) fn new(
        storage: &'a mut [[u8; 2]],
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        background: Rgb565,
    ) -> Self {
        let pixels = &mut storage[..usize::from(width) * usize::from(height)];
        pixels.fill(background.to_be_bytes());
        Self {
            panel_type: false,
            pixels,
            x,
            y,
            width,
            height,
        }
    }

    fn bounds(&self) -> Rectangle {
        Rectangle::new(
            Point::new(i32::from(self.x), i32::from(self.y)),
            Size::new(u32::from(self.width), u32::from(self.height)),
        )
    }

    pub(super) fn with_panel_type(mut self, enabled: bool) -> Self {
        self.panel_type = enabled;
        self
    }

    pub(super) fn mask(
        &mut self,
        at: Point,
        mask: super::lettering::Mask,
        split: usize,
        colors: [Rgb565; 2],
    ) {
        let left = at.x - i32::from(self.x);
        let top = at.y - i32::from(self.y);
        for y in (-top).max(0)..(mask.height() as i32).min(i32::from(self.height) - top) {
            let start = (top + y) as usize * usize::from(self.width);
            for x in (-left).max(0)..(mask.width() as i32).min(i32::from(self.width) - left) {
                super::lettering::blend(
                    &mut self.pixels[start + (left + x) as usize],
                    colors[usize::from(x as usize >= split)],
                    mask.coverage(x as usize, y as usize),
                );
            }
        }
    }

    pub(super) fn panel_text(
        &mut self,
        name: &str,
        mut point: Point,
        alignment: Alignment,
        ink: Rgb565,
        face: super::lettering::Font,
    ) {
        let advance = face.width() as i32;
        let width = name.len() as i32 * advance;
        point.x -= match alignment {
            Alignment::Left => 0,
            Alignment::Right => (width - 1).max(0),
            Alignment::Center => width / 2,
        };
        for byte in name.bytes() {
            self.mask(point, face.glyph(byte), 0, [ink; 2]);
            point.x += advance;
        }
    }

    fn strip(&mut self, index: usize, y: u16, strip: ChannelStrip, peak: u8) {
        let colors = strip.colors();
        let y = i32::from(y);
        self.rect(Point::new(5, y), Size::new(230, 45), colors.surface);
        if strip.focused {
            self.rect(Point::new(5, y), Size::new(2, 45), colors.accent);
        }
        let number = if strip.focused {
            colors.accent
        } else {
            colors.label
        };
        self.title(["1", "2", "3", "4"][index], Point::new(11, y + 3), number);
        let (state, fill, ink) = match (strip.controls.enabled, strip.pattern_enabled) {
            (false, _) => ("OFF", BACKGROUND, colors.ink),
            (true, false) => ("LIVE", rgb565(rack::LIVE), rgb565(rack::INK)),
            (true, true) => ("ON", colors.accent, rgb565(rack::INK)),
        };
        self.rect(Point::new(92, y + 2), Size::new(28, 14), rgb565(rack::EDGE));
        self.rect(Point::new(93, y + 3), Size::new(26, 12), fill);
        self.label(state, Point::new(106, y + 4), Alignment::Center, ink);
        let (lens, letter) = if strip.soloed {
            (rgb565(rack::HOT), rgb565(rack::INK))
        } else {
            (rgb565(rack::EDGE), colors.label)
        };
        self.rect(Point::new(121, y + 2), Size::new(12, 14), lens);
        self.label("S", Point::new(127, y + 4), Alignment::Center, letter);
        self.panel_text(
            strip.part.name(),
            Point::new(25, y + 3),
            Alignment::Left,
            if strip.controls.enabled {
                colors.ink
            } else {
                colors.label
            },
            super::lettering::HEADING,
        );
        self.meter(y as u16, peak);
        let Strip {
            level,
            reverb,
            delay,
            ..
        } = strip.controls;
        let rail = i32::from(METER_X) + 3;
        let travel = i32::from(METER_WIDTH) - 7;
        let thumb = rail + travel * i32::from(level) / i32::from(MAX_LEVEL);
        let unity = rail + travel * i32::from(UNITY) / i32::from(MAX_LEVEL);
        self.rect(
            Point::new(rail, y + 34),
            Size::new(travel as u32 + 1, 3),
            rgb565(rack::INK),
        );
        self.rect(
            Point::new(rail, y + 34),
            Size::new((thumb - rail) as u32, 3),
            colors.accent,
        );
        self.rect(Point::new(unity, y + 30), Size::new(1, 11), colors.label);
        self.rect(Point::new(thumb - 3, y + 31), Size::new(7, 9), colors.ink);
        self.rect(Point::new(thumb, y + 32), Size::new(1, 7), colors.surface);
        self.label(
            str::from_utf8(&decibels(level)).expect("ASCII fader"),
            Point::new(165, y + 5),
            Alignment::Right,
            colors.label,
        );
        for ((x, value), accent) in CENTERS
            .into_iter()
            .zip([reverb, delay])
            .zip([rack::REVERB, rack::DELAY])
        {
            let readout = percent(value);
            self.small_knob(
                Point::new(x, y + 17),
                value,
                UNITY,
                [BACKGROUND, rgb565(rack::EDGE), rgb565(accent)],
            );
            self.label(
                str::from_utf8(&readout).expect("ASCII readout"),
                Point::new(x, y + 30),
                Alignment::Center,
                colors.label,
            );
        }
    }

    fn meter(&mut self, y: u16, peak: u8) {
        for segment in 0..SEGMENTS {
            let fill = if segment >= usize::from(peak) {
                rgb565(rack::INK)
            } else {
                match segment {
                    0..=6 => rgb565(rack::LIVE),
                    7..=10 => rgb565(rack::HOT),
                    _ => rgb565(rack::PEAK),
                }
            };
            self.rect(
                Point::new(
                    i32::from(METER_X) + 12 * segment as i32,
                    i32::from(y + METER_Y),
                ),
                Size::new(10, u32::from(METER_HEIGHT)),
                fill,
            );
        }
    }

    pub(super) fn fx_tabs(&mut self, channel: Channel, view: View, theme: &PanelColors) {
        super::badge::draw(self, channel, Point::zero());
        let beat = matches!(view, View::BeatFx(_));
        for (left, name, active) in [(28, "BEAT FX", beat), (118, "CHANNEL FX", !beat)] {
            let colors = theme.row(active);
            self.rect(Point::new(left, 1), Size::new(88, 14), colors.fill);
            self.label(
                name,
                Point::new(left + 44, 3),
                Alignment::Center,
                colors.ink,
            );
        }
    }

    pub(super) fn rack_row(&mut self, y: i32, selected: bool, colors: &RackColors) {
        self.rect(Point::new(4, y), Size::new(232, 38), colors.surface);
        // The device color sits above its title, clear of the dial labels and status.
        self.rect(Point::new(10, y + 1), Size::new(60, 2), colors.accent);
        if selected {
            self.rect(Point::new(4, y), Size::new(2, 38), rgb565(rack::LEVEL));
        }
    }

    pub(super) fn rack_dial(
        &mut self,
        top: Point,
        label: &str,
        position: u8,
        readout: &str,
        colors: &RackColors,
    ) {
        self.label(label, top, Alignment::Center, colors.label);
        self.small_knob(
            top + Point::new(0, 17),
            position,
            UNITY,
            [BACKGROUND, rgb565(rack::EDGE), colors.accent],
        );
        self.label(
            readout,
            top + Point::new(0, 27),
            Alignment::Center,
            colors.ink,
        );
    }

    pub(super) fn small_knob(&mut self, center: Point, value: u8, max: u8, colors: [Rgb565; 3]) {
        self.draw_knob(
            center,
            Point::from(dial_pointer(value, max)) * 6 / 7,
            15,
            3,
            colors,
        );
    }

    pub(super) fn knob(&mut self, center: Point, value: u8, max: u8, colors: [Rgb565; 3]) {
        self.draw_knob(center, dial_pointer(value, max).into(), 21, 2, colors);
    }

    fn draw_knob(
        &mut self,
        center: Point,
        tip: Point,
        diameter: u32,
        stroke: u32,
        [face, rim, ink]: [Rgb565; 3],
    ) {
        let body = PrimitiveStyleBuilder::new()
            .fill_color(face)
            .stroke_color(rim)
            .stroke_width(1)
            .build();
        Circle::with_center(center, diameter)
            .into_styled(body)
            .draw(self)
            .expect("infallible strip");
        Line::new(center, center + tip)
            .into_styled(PrimitiveStyle::with_stroke(ink, stroke))
            .draw(self)
            .expect("infallible strip");
    }

    #[inline(never)]
    pub(super) fn rect(&mut self, point: Point, size: Size, color: Rgb565) {
        self.fill_solid(&Rectangle::new(point, size), color)
            .expect("infallible strip");
    }

    // Share the title renderer across the instrument faceplates.
    #[inline(never)]
    pub(super) fn title(&mut self, name: &str, point: Point, color: Rgb565) {
        if self.panel_type {
            return self.panel_text(
                name,
                point,
                Alignment::Left,
                color,
                super::lettering::HEADING,
            );
        }
        FONT_7X13_BOLD.draw(
            name,
            point,
            Alignment::Left,
            self.bounds(),
            self.pixels,
            color.to_be_bytes(),
        );
    }

    // Keep one copy of the text renderer across the many panel label call sites.
    #[inline(never)]
    pub(super) fn label(&mut self, name: &str, point: Point, alignment: Alignment, color: Rgb565) {
        if self.panel_type {
            return self.panel_text(name, point, alignment, color, super::lettering::LEGEND);
        }
        FONT_6X10.draw(
            name,
            point,
            alignment,
            self.bounds(),
            self.pixels,
            color.to_be_bytes(),
        );
    }

    /// Composite the picker over an already shaded cell drawn in local coordinates.
    pub(super) fn overlay_at(&mut self, list: &Selector, x: u16, y: u16) {
        list.overlay(
            Window::new(x.into(), y.into(), self.width.into(), self.height.into()),
            self.pixels,
        );
    }

    pub(super) fn compose(&mut self, list: &Selector) {
        if !list.visible() {
            return;
        }
        let width = usize::from(self.width);
        for (i, pixel) in self.pixels.iter_mut().enumerate() {
            let x = usize::from(self.x) + i % width;
            let y = usize::from(self.y) + i / width;
            let [a, b] = *pixel;
            let color = Rgb565::new(a >> 3, ((a & 7) << 3) | (b >> 5), b & 31);
            let background = list.shade(color);
            *pixel = if (selector::LEFT..selector::RIGHT).contains(&x)
                && (selector::TOP..selector::BOTTOM).contains(&y)
            {
                list.pixel(x, y, background)
            } else {
                background
            }
            .to_be_bytes();
        }
    }
}

impl OriginDimensions for Band<'_> {
    fn size(&self) -> Size {
        Size::new(u32::from(SIZE), u32::from(SIZE))
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Pixel indexes only use the clipped band coordinates"
)]
impl DrawTarget for Band<'_> {
    type Color = Rgb565;
    type Error = Infallible;

    fn fill_solid(&mut self, area: &Rectangle, color: Rgb565) -> Result<(), Infallible> {
        let clipped = area.intersection(&self.bounds());
        if clipped.size.width != 0 {
            let x = (clipped.top_left.x - i32::from(self.x)) as usize;
            let y = (clipped.top_left.y - i32::from(self.y)) as usize;
            self.pixels
                .chunks_exact_mut(usize::from(self.width))
                .skip(y)
                .take(clipped.size.height as usize)
                .for_each(|row| row[x..x + clipped.size.width as usize].fill(color.to_be_bytes()));
        }
        Ok(())
    }

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Infallible>
    where
        I: IntoIterator<Item = Pixel<Rgb565>>,
    {
        for Pixel(p, color) in pixels {
            let x = p.x - i32::from(self.x);
            let y = p.y - i32::from(self.y);
            if (0..i32::from(self.width)).contains(&x) && (0..i32::from(self.height)).contains(&y) {
                self.pixels[y as usize * usize::from(self.width) + x as usize] =
                    color.to_be_bytes();
            }
        }
        Ok(())
    }
}

fn decibels(gain: u8) -> [u8; 5] {
    if gain == 0 {
        return *b" MUTE";
    }
    // The UI rounds to a whole dB. DSP retains the full Q7 resolution.
    let level = F32Ext::round(6.020_6 * F32Ext::log2(f32::from(gain) / f32::from(UNITY))) as i8;
    let d = level.unsigned_abs();
    let sign = match level.cmp(&0) {
        core::cmp::Ordering::Less => b'-',
        core::cmp::Ordering::Equal => b' ',
        core::cmp::Ordering::Greater => b'+',
    };
    if d >= 10 {
        [sign, digit(d / 10), digit(d % 10), b'd', b'B']
    } else {
        [b' ', sign, digit(d), b'd', b'B']
    }
}

pub(super) fn percent(gain: u8) -> [u8; 5] {
    let pct = (u16::from(gain) * 100 + 64) / u16::from(UNITY);
    let pct = u8::try_from(pct).expect("unity send");
    [
        if pct == 100 { b'1' } else { b' ' },
        if pct >= 10 {
            digit((pct / 10) % 10)
        } else {
            b' '
        },
        digit(pct % 10),
        b'%',
        b' ',
    ]
}

fn digit(digit: u8) -> u8 {
    b'0'.saturating_add(digit)
}
