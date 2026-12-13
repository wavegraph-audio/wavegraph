//! Charcoal 808 faceplate with panel-linked dials and six illuminated rhythm switches.

use super::{drums::STEP_COLORS_808, mixer::Band, selector::Selector, style::TR808};
use crate::{panel::Channel, sequencer::DrumLamp};
use fm1_graphics::Rgb565;
use fm1_graphics::embedded_graphics::{
    pixelcolor::RgbColor,
    prelude::{Point, Size},
    text::Alignment,
};
use fm1_rticx::bsp::display::Error;
use wavegraph_808::Controls;
use wavegraph_909::Voice;
use wavegraph_ui::{
    Led, Paint as _,
    embedded::{Embedded, rgb565},
    palette::{self, drums as lamps, rack},
};

const RIM: Rgb565 = rgb565(palette::TR808.seam);
const RUBBER: Rgb565 = TR808.surface;
const PANEL: Rgb565 = TR808.face;
const CONTROLS_X: u16 = 111;

pub(super) async fn status(
    lcd: &mut super::PanelDisplay<'_>,
    pixels: &mut [[u8; 2]],
    selector: &Selector,
    (channel, kit_scope, transport): (Channel, bool, &str),
) -> Result<(), Error> {
    let mut window = Band::new(pixels, 0, 0, 103, 15, selector.shade(RUBBER)).with_panel_type(true);
    let ink = selector.shade(TR808.ink);
    let left = Alignment::Left;
    window.label(channel.short_label(), Point::new(3, 3), left, ink);
    window.label(
        if kit_scope { "KIT" } else { "DAC" },
        Point::new(29, 3),
        left,
        ink,
    );
    let lamp = match transport {
        "PLAY" => rgb565(rack::LIVE),
        "MUTE" => TR808.accent,
        _ => rgb565(lamps::OFF_808),
    };
    window.rect(Point::new(58, 6), Size::new(5, 4), selector.shade(lamp));
    window.label(transport, Point::new(69, 3), left, ink);
    lcd.write_rect(8, 34, 103, 15, window.pixels).await
}

pub(super) async fn controls(
    lcd: &mut super::PanelDisplay<'_>,
    pixels: &mut [[u8; 2]],
    selector: &Selector,
    c: Controls,
    previous: Option<Controls>,
) -> Result<(), Error> {
    let paper = selector.shade(PANEL);
    let ink = selector.shade(TR808.ink);
    if previous.is_none() {
        for (x, title) in [(CONTROLS_X, "BASS DRUM"), (CONTROLS_X + 60, "SNARE")] {
            let mut group = Band::new(pixels, 0, 0, 60, 10, paper).with_panel_type(true);
            group.label(title, Point::new(30, 0), Alignment::Center, ink);
            lcd.write_rect(x, 0, 60, 10, group.pixels).await?;
        }
    }
    let old = previous.map(Controls::knobs);
    for (i, (name, value)) in ["TONE", "DECAY", "TONE", "SNAP"]
        .into_iter()
        .zip(c.knobs())
        .enumerate()
    {
        if old.is_some_and(|v| v[i] == value) {
            continue;
        }
        let mut dial = Band::new(pixels, 0, 0, 30, 41, paper).with_panel_type(true);
        dial.knob(
            Point::new(15, 10),
            value,
            127,
            [
                selector.shade(RUBBER),
                selector.shade(RIM),
                selector.shade(TR808.accent),
            ],
        );
        dial.label(name, Point::new(15, 21), Alignment::Center, ink);
        let digits = [
            b'0' + value / 100,
            b'0' + value / 10 % 10,
            b'0' + value % 10,
        ];
        dial.label(
            core::str::from_utf8(&digits).expect("ASCII digits"),
            Point::new(15, 31),
            Alignment::Center,
            selector.shade(TR808.accent),
        );
        lcd.write_rect(CONTROLS_X + 30 * i as u16, 10, 30, 41, dial.pixels)
            .await?;
    }
    Ok(())
}

// An unlit switch retains the pigment of its molded cap. A strike lights the
// lens and depresses the cap; the tail holds the lamp at an intermediate level.
const SWITCHES: [(Voice, &str, Rgb565); 6] = [
    (Voice::Kick, "KICK", STEP_COLORS_808[0]),
    (Voice::Snare, "SNARE", STEP_COLORS_808[1]),
    (Voice::ClosedHat, "CL HH", STEP_COLORS_808[1]),
    (Voice::OpenHat, "OP HH", STEP_COLORS_808[2]),
    (Voice::Clap, "CLAP", STEP_COLORS_808[2]),
    (Voice::Ride, "BELL", STEP_COLORS_808[3]),
];

pub(super) async fn switches(
    lcd: &mut super::PanelDisplay<'_>,
    pixels: &mut [[u8; 2]],
    selector: &Selector,
    lamps: [DrumLamp; 6],
    previous: Option<[DrumLamp; 6]>,
) -> Result<(), Error> {
    for (i, (voice, name, color)) in SWITCHES.into_iter().enumerate() {
        let x = 2 + 40 * i as u16;
        if previous.is_none() {
            let mut legend =
                Band::new(pixels, 0, 0, 36, 12, selector.shade(PANEL)).with_panel_type(true);
            legend.label(
                name,
                Point::new(18, 0),
                Alignment::Center,
                selector.shade(TR808.ink),
            );
            lcd.write_rect(x, 189, 36, 12, legend.pixels).await?;
        }
        let lamp = lamps[voice as usize];
        if previous.is_some_and(|old| old[voice as usize] == lamp) {
            continue;
        }
        let (travel, face, lens) = match lamp {
            DrumLamp::Off => (0, color, lamps::OFF_808),
            DrumLamp::Tail => (0, highlight(color, 2), lamps::ON_808),
            DrumLamp::Strike => (2, highlight(color, 5), lamps::STRIKE_808),
        };
        let mut cap = Band::new(pixels, 0, 0, 36, 33, selector.shade(PANEL)).with_panel_type(true);
        for (left, top, w, h, ink) in [
            (0, 0, 36, 33, RUBBER),
            (1, 1, 34, 31, Rgb565::BLACK),
            (3, 2 + travel, 30, 28 - travel as u32, shadow(color)),
            (4, 2 + travel, 28, 23, face),
            (4, 2 + travel, 28, 2, highlight(face, 3)),
            (7, 20 + travel, 22, 1, shadow(face)),
            (7, 21 + travel, 22, 1, highlight(face, 2)),
        ] {
            cap.rect(Point::new(left, top), Size::new(w, h), selector.shade(ink));
        }
        Led {
            origin: wavegraph_ui::Point::new(11, 6 + travel),
            width: 14,
            rim: selector.shade(rgb565(lamps::RIM)),
            lens: selector.shade(rgb565(lens)),
            core: None,
        }
        .paint(&mut Embedded::new(&mut cap))
        .expect("infallible framebuffer");
        lcd.write_rect(x, 202, 36, 33, cap.pixels).await?;
    }
    Ok(())
}

fn shadow(c: Rgb565) -> Rgb565 {
    Rgb565::new(c.r() / 2, c.g() / 2, c.b() / 2)
}

fn highlight(c: Rgb565, amount: u8) -> Rgb565 {
    Rgb565::new(
        (c.r() + amount).min(31),
        (c.g() + 2 * amount).min(63),
        (c.b() + amount).min(31),
    )
}
