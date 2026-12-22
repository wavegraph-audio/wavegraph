//! Channel modulation panel. Only rows whose controls changed are transferred.
use super::{BAND, PanelColors, WIDTH, controls::Reading, mixer::Band};
use crate::{firmware::Labels, lfo::Controls, panel::Channel};
use core::fmt::Write;
use fm1_graphics::embedded_graphics::{
    prelude::{Point, Size},
    text::Alignment,
};
use fm1_rticx::bsp::display::{Error, SIZE};
use heapless::String;
use wavegraph_lfo::Shape;

pub(super) async fn paint(
    lcd: &mut super::PanelDisplay<'_>,
    pixels: &mut [[u8; 2]; BAND * WIDTH],
    labels: &Labels,
    theme: &PanelColors,
    previous: Option<(Channel, Controls)>,
) -> Result<(), Error> {
    let c = labels.lfo;
    let positions = c.panel_positions(labels.focus);
    let shape = match c.shape() {
        Shape::Sine => "SINE",
        Shape::Triangle => "TRIANGLE",
        Shape::Saw => "SAW",
        Shape::Square => "SQUARE",
    };
    let target = c.target(labels.focus).name;
    let mut rate_text = String::new();
    let rate = if c.sync {
        c.division_name()
    } else {
        Reading::TenthsHz(u16::from(c.tenths_hz())).text(&mut rate_text)
    };
    let mut depth = String::<4>::new();
    write!(
        depth.as_mut_view(),
        "{}%",
        (u16::from(c.depth) * 100 + 63) / 127
    )
    .expect("depth percent");
    let rows = [
        ("1  WAVE", shape),
        ("2  RATE", rate),
        ("3  DEPTH / CC1", depth.as_str()),
        ("4  TARGET", target),
        ("SELECT", if c.sync { "TEMPO" } else { "FREE" }),
        ("SEL", if c.enabled { "ON" } else { "OFF" }),
    ];
    for y in (0..SIZE).step_by(BAND) {
        let row = usize::from(y.saturating_sub(40) / 32);
        let (x, width) = if let Some((channel, p)) = previous {
            if y < 40 {
                if channel == labels.channel || !(8..24).contains(&y) {
                    continue;
                }
                (196, 25) // The four-character channel label ends at x220.
            } else {
                let unchanged = match row {
                    0 => p.shape() == c.shape(),
                    1 => {
                        p.sync == c.sync
                            && p.tenths_hz() == c.tenths_hz()
                            && p.division_name() == c.division_name()
                    }
                    2 => p.depth == c.depth,
                    3 => p.target(labels.focus).route == c.target(labels.focus).route,
                    4 => p.sync == c.sync,
                    5 => p.enabled == c.enabled,
                    _ => true,
                };
                if unchanged {
                    continue;
                }
                (92, 140) // Includes the actuator's full travel and the exact reading.
            }
        } else {
            (0, SIZE)
        };
        let mut band = Band::new(pixels, x, y, width, BAND as u16, theme.face)
            .with_panel_type(super::lettering::panel_type(labels.focus));
        if y < 40 {
            let title = panel_format!(20; "{} LFO", labels.focus.name()).expect("short title");
            band.title(&title, Point::new(10, 8), theme.ink);
            band.label(
                labels.channel.label(),
                Point::new(220, 11),
                Alignment::Right,
                theme.ink,
            );
            band.rect(Point::new(10, 35), Size::new(220, 2), theme.accent);
        } else if let Some(&(label, value)) = rows.get(row) {
            let top = 48 + i32::from(y.saturating_sub(40) / 32) * 32;
            band.label(label, Point::new(10, top), Alignment::Left, theme.ink);
            let center = Point::new(119, top + 5);
            if let Some(&(setting, max)) = positions.get(row) {
                if row == 0 || row == 3 || (row == 1 && c.sync) {
                    band.slide_switch(center, setting, max, theme);
                } else {
                    band.knob(
                        center,
                        setting,
                        max,
                        [theme.surface, theme.muted, theme.accent],
                    );
                }
            } else {
                band.slide_switch(
                    center,
                    u8::from(if row == 4 { c.sync } else { c.enabled }),
                    1,
                    theme,
                );
            }
            band.label(
                value,
                Point::new(229, top),
                Alignment::Right,
                theme.selected.fill,
            );
        }
        lcd.write_rect(x, y, width, BAND as u16, band.pixels)
            .await?;
    }
    Ok(())
}
