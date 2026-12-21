//! Voice mode selector for the four-voice instruments.

use super::{BAND, PanelColors, WIDTH, mixer::Band};
use crate::{
    firmware::Labels,
    instrument::{GuitarMode, Part},
    panel::{Channel, MemoryFeedback, MemoryView},
};
use core::fmt::Write;
use fm1_graphics::embedded_graphics::{
    prelude::{Point, Size},
    text::Alignment,
};
use fm1_rticx::bsp::display::{Error, SIZE};
use heapless::String;
use wavegraph_polysynth::{Chord, VoiceMode};

// Use the same semitone readout for the sounding shape and the selected
// memory. The two can differ while browsing or inverting a recalled chord.
fn intervals(chord: Chord) -> String<16> {
    let mut text = String::new();
    for offset in chord.intervals().into_iter().flatten() {
        write!(text.as_mut_view(), " {offset:+}").expect("four signed intervals");
    }
    text
}

pub(super) async fn paint(
    lcd: &mut super::PanelDisplay<'_>,
    pixels: &mut [[u8; 2]; BAND * WIDTH],
    labels: &Labels,
    theme: &PanelColors,
    previous: Option<(Channel, VoiceMode, GuitarMode, MemoryView)>,
) -> Result<(), Error> {
    let (face, ink, accent) = (theme.face, theme.ink, theme.accent);
    let guitar = labels.focus == Part::Guitar;
    let memory = labels.memory;
    let mut reading = String::new();
    let (selected, value, hint) = if guitar {
        match labels.guitar_mode {
            GuitarMode::Slide => (0, "Overlap keys to slide", ""),
            GuitarMode::Poly => (1, "Play up to four notes", ""),
        }
    } else {
        match labels.mode {
            VoiceMode::Poly => (0, "One voice per key", "Hold 2-4 keys to learn a chord"),
            VoiceMode::Chord(chord) => {
                reading = intervals(chord);
                (1, chord.name(), "ALGO / K1  Type      K2  Invert")
            }
            VoiceMode::Unison | VoiceMode::Spread(_) => {
                let spread = labels.mode.spread().expect("unison");
                write!(reading.as_mut_view(), "{spread}%").expect("unison spread");
                (2, "Detune", "ALGO / K1  Spread")
            }
        }
    };
    let slot = panel_format!(8; "K3  M{}", memory.slot.saturating_add(1)).expect("memory slot");
    let saved = memory.stored.map(intervals);
    let feedback = match memory.feedback {
        MemoryFeedback::Idle => "LEARN   Lowest key sets the root",
        MemoryFeedback::Learned => "LEARNED   Turn K4 left to recall",
        MemoryFeedback::Invalid => "Hold 2-4 keys within two octaves",
        MemoryFeedback::Recalled => "RECALLED",
        MemoryFeedback::Empty => "No chord stored here",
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
            Some((_, mode, guitar_mode, _))
                if (mode != labels.mode && (64..144).contains(&y))
                    || (guitar_mode != labels.guitar_mode && (64..168).contains(&y)) =>
            {
                (0, SIZE)
            }
            Some((_, _, _, old)) if !guitar && old != memory && (144..192).contains(&y) => {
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
            104..168 if guitar => {
                band.title(value, Point::new(12, 143), theme.selected.fill);
            }
            104..144 => {
                band.title(value, Point::new(12, 108), theme.selected.fill);
                band.label(&reading, Point::new(225, 110), Alignment::Right, ink);
                band.label(hint, Point::new(12, 129), Alignment::Left, ink);
            }
            144..192 if !guitar => {
                band.rect(Point::new(12, 146), Size::new(214, 1), accent);
                band.title(&slot, Point::new(12, 154), accent);
                band.label(
                    saved.as_deref().unwrap_or("EMPTY"),
                    Point::new(225, 156),
                    Alignment::Right,
                    ink,
                );
                band.label(feedback, Point::new(12, 175), Alignment::Left, ink);
            }
            192.. if guitar => {
                band.label(
                    "SELECT   Mode      SEL   Next",
                    Point::new(12, 197),
                    Alignment::Left,
                    ink,
                );
                band.label("EDIT  Back", Point::new(12, 216), Alignment::Left, ink);
            }
            192.. => {
                band.label(
                    "K4  Left recall    Right learn",
                    Point::new(12, 195),
                    Alignment::Left,
                    ink,
                );
                band.label(
                    "SELECT  Mode   SEL  Next  EDIT Back",
                    Point::new(12, 216),
                    Alignment::Left,
                    ink,
                );
            }
            _ => (),
        }
        lcd.write_rect(x, y, width, BAND as u16, band.pixels)
            .await?;
    }
    Ok(())
}
