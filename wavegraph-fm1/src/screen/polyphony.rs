//! Voice mode selector for the four-voice instruments.

use super::{BAND, PanelColors, WIDTH, mixer::Band};
use crate::{
    firmware::Labels,
    instrument::{GuitarMode, Part},
    panel::Channel,
};
use fm1_graphics::embedded_graphics::{
    prelude::{Point, Size},
    text::Alignment,
};
use fm1_rticx::bsp::display::{Error, SIZE};
use wavegraph_polysynth::VoiceMode;

pub(super) async fn paint(
    lcd: &mut super::PanelDisplay<'_>,
    pixels: &mut [[u8; 2]; BAND * WIDTH],
    labels: &Labels,
    theme: &PanelColors,
    previous: Option<(Channel, VoiceMode, GuitarMode)>,
) -> Result<(), Error> {
    let (face, ink, accent) = (theme.face, theme.ink, theme.accent);
    let guitar = labels.focus == Part::Guitar;
    let (selected, value) = if guitar {
        match labels.guitar_mode {
            GuitarMode::Slide => (0, "Overlap keys to slide"),
            GuitarMode::Poly => (1, "Play up to four notes"),
        }
    } else {
        match labels.mode {
            VoiceMode::Poly => (0, "One voice per key"),
            VoiceMode::Chord(chord) => (1, chord.name()),
            VoiceMode::Unison => (2, "Four detuned voices"),
        }
    };
    // Fill the same 214 pixels with two buttons and a six-pixel gap
    // or three buttons and two five-pixel gaps.
    const GUITAR_MODES: &[&str] = &[GuitarMode::Slide.label(), GuitarMode::Poly.label()];
    let (choices, button, stride): (&[&str], u16, i32) = if guitar {
        (GUITAR_MODES, 104, 110)
    } else {
        (&["POLY", "CHORD", "UNISON"], 68, 73)
    };
    for y in (0..SIZE).step_by(BAND) {
        let (x, width) = match previous {
            Some((channel, ..)) if channel != labels.channel && (8..24).contains(&y) => (200, 25),
            Some((_, mode, guitar_mode))
                if (mode != labels.mode || guitar_mode != labels.guitar_mode)
                    && (64..168).contains(&y) =>
            {
                (0, SIZE)
            }
            Some(_) => continue,
            None => (0, SIZE),
        };
        let mut band = Band::new(pixels, x, y, width, BAND as u16, face);
        match y {
            0..48 => {
                band.label(
                    labels.focus.name(),
                    Point::new(12, 10),
                    Alignment::Left,
                    accent,
                );
                band.label(
                    labels.channel.label(),
                    Point::new(224, 10),
                    Alignment::Right,
                    ink,
                );
                band.title("VOICE MODE", Point::new(12, 29), ink);
            }
            64..104 => {
                for (i, &label) in choices.iter().enumerate() {
                    let x = 12 + i32::try_from(i).expect("at most three modes") * stride;
                    let active = i == selected;
                    band.rect(
                        Point::new(x, 66),
                        Size::new(u32::from(button), 32),
                        if active { theme.selected.fill } else { ink },
                    );
                    if !active {
                        band.rect(
                            Point::new(x + 1, 67),
                            Size::new(u32::from(button - 2), 30),
                            face,
                        );
                    }
                    band.label(
                        label,
                        Point::new(x + i32::from(button / 2), 77),
                        Alignment::Center,
                        if active { theme.selected.ink } else { ink },
                    );
                }
            }
            112..168 => {
                if !guitar && selected == 1 {
                    band.label(
                        "ALGORITHM / KNOB 1   CHORD TYPE",
                        Point::new(12, 117),
                        Alignment::Left,
                        ink,
                    );
                }
                band.title(value, Point::new(12, 143), theme.selected.fill);
            }
            192.. => {
                band.label(
                    "SELECT   Mode      SEL   Next",
                    Point::new(12, 197),
                    Alignment::Left,
                    ink,
                );
                band.label("EDIT  Back", Point::new(12, 216), Alignment::Left, ink);
            }
            _ => (),
        }
        lcd.write_rect(x, y, width, BAND as u16, band.pixels)
            .await?;
    }
    Ok(())
}
