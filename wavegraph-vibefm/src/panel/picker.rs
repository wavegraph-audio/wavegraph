//! The mint row follows the encoder. LOADED stays beside the instrument
//! still playing on this channel until the player confirms the change.

use super::{Frame, ink, scheme, synth};
use crate::instrument::Instrument;
use wavegraph_ui::{
    Point, Rect,
    embedded::rgb565,
    embedded_graphics::prelude::Point as Pixel,
    lettering::{self, GRID, HEADING},
    palette::{self, rack},
};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct View {
    pub(super) channel: usize,
    pub(super) assigned: Instrument,
    pub(super) choice: Instrument,
    pub(super) held: bool,
}

/// The gutters belong to neither row. Use the same bounds for taps and paint.
fn rows() -> impl Iterator<Item = (Instrument, Rect)> {
    Instrument::ALL.into_iter().enumerate().map(|(i, model)| {
        // The three drum and bass marks need the original 32-pixel rows.
        // Five 29-pixel synth rows and seven gutters fit below the header.
        let i = i32::try_from(i).expect("picker row");
        let y = 33 + 30 * i + 3 * i.min(3);
        (
            model,
            Rect {
                origin: Point::new(8, y),
                width: 464,
                height: if i < 3 { 32 } else { 29 },
            },
        )
    })
}

pub(crate) fn hit(x: i32, y: i32) -> Option<Instrument> {
    rows()
        .find(|(_, rect)| rect.contains(Point::new(x, y)))
        .map(|(model, _)| model)
}

impl View {
    pub(super) fn draw(self, frame: &mut Frame<'_>, previous: Option<Self>) {
        let previous = previous.filter(|old| old.channel == self.channel && old.held == self.held);
        if previous.is_none() {
            let back = rgb565(rack::BACK);
            frame.rect(0, 32, 480, 250, back);
        }
        for (instrument, bounds) in rows() {
            let state = |v: Self| (v.choice == instrument, v.assigned == instrument);
            if previous.is_none_or(|old| state(old) != state(self)) {
                self.row(frame, instrument, bounds);
            }
        }
    }

    fn row(self, frame: &mut Frame<'_>, instrument: Instrument, bounds: Rect) {
        let Point { x, y } = bounds.origin;
        let colors = scheme(instrument);
        let (mark, title, description) = match instrument {
            Instrument::Tb303 => (
                Some(lettering::TB303),
                "BASS LINE",
                "Saw, square, accent, and slide",
            ),
            Instrument::Tr808 => (
                Some(lettering::TR808),
                "RHYTHM COMPOSER",
                "Kick, snare, clap, hats, and cowbell",
            ),
            Instrument::Tr909 => (
                Some(lettering::TR909),
                "RHYTHM COMPOSER",
                "Kick, snare, clap, hats, and ride",
            ),
            Instrument::Mono => (
                None,
                "SUBTRACTIVE SYNTH",
                "Four waves, pulse width, and two envelopes",
            ),
            Instrument::Poly => (
                None,
                "SIX-VOICE SYNTH",
                "Play chords or harmonize a single key",
            ),
            Instrument::Hoover => (
                None,
                "SIX-VOICE SYNTH",
                "Swept pitch, PWM, and stereo chorus",
            ),
            Instrument::Guitar => (
                None,
                "SIX-VOICE GUITAR",
                "Glass, nylon, and fretless bass with bend",
            ),
            Instrument::Supersaw => (
                None,
                "SIX-VOICE SYNTH",
                "Seven detuned saws per key, two envelopes",
            ),
        };
        let selected = self.choice == instrument;
        let (bed, print, detail) = if selected {
            (rack::LEVEL, rack::INK, rack::INK)
        } else {
            (rack::PLATE, rack::TEXT, rack::MUTED)
        };
        let bed = rgb565(bed);
        frame.rect(x, y, bounds.width, bounds.height, bed);
        let face = rgb565(colors.face);
        frame.rect(x + 3, y, 136, bounds.height, face);
        let logo = ink(face, rgb565(colors.ink));
        if let Some(mark) = mark {
            let mark_x = x + 71 - i32::try_from(mark.width()).expect("instrument mark") / 2;
            let mark_y = y + 16 - i32::try_from(mark.height()).expect("instrument mark") / 2;
            frame.mask(Pixel::new(mark_x, mark_y), mark, 1, logo);
        } else if instrument == Instrument::Hoover {
            frame.text(Pixel::new(x + 17, y + 7), instrument.name(), GRID, 1, logo);
            frame.mask(Pixel::new(x + 101, y), super::hoover::MINI, 1, logo);
        } else {
            frame.text(Pixel::new(x + 17, y + 7), instrument.name(), GRID, 1, logo);
        }
        let stripe = match instrument {
            Instrument::Tb303 => [palette::TB303.accent; 4],
            Instrument::Tr808 => palette::TR808_KEYS,
            Instrument::Tr909 => [palette::TR909.accent; 4],
            Instrument::Mono => [rack::EQ, rack::EQ, rack::REVERB, rack::REVERB],
            Instrument::Poly => [synth::RED, synth::RED, synth::ORANGE, synth::ORANGE],
            Instrument::Hoover | Instrument::Guitar => [colors.accent; 4],
            Instrument::Supersaw => {
                let cyan = colors.scope.trace;
                [colors.accent, colors.accent, cyan, cyan]
            }
        };
        for (i, color) in stripe.into_iter().enumerate() {
            let left = x + 3 + i32::try_from(i).expect("four groups") * 34;
            let bottom = y + i32::try_from(bounds.height).expect("row height");
            frame.rect(left, bottom - 2, 34, 2, rgb565(color));
        }
        frame.text(
            Pixel::new(x + 153, y + 1),
            title,
            GRID,
            1,
            ink(bed, rgb565(print)),
        );
        frame.text(
            Pixel::new(x + 153, y + 16),
            description,
            HEADING,
            1,
            ink(bed, rgb565(detail)),
        );
        if self.assigned == instrument {
            let lamp = rgb565(rack::INK);
            frame.rect(x + 395, y + 2, 59, 17, lamp);
            frame.text(
                Pixel::new(x + 404, y + 4),
                "LOADED",
                HEADING,
                1,
                ink(lamp, rgb565(rack::LIVE)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::PIXELS;
    use wavegraph_ui::embedded_graphics::pixelcolor::IntoStorage;

    #[test]
    fn every_row_matches_its_touch_area_and_leaves_a_gutter() {
        for (model, area) in rows() {
            let Point { x, y } = area.origin;
            let right = x + i32::try_from(area.width).expect("row width");
            let bottom = y + i32::try_from(area.height).expect("row height");
            assert!(y >= 32 && bottom <= 282);
            assert_eq!(hit(x, y), Some(model));
            assert_eq!(hit(right - 1, bottom - 1), Some(model));
            assert_eq!(hit(right, y), None);
            assert_eq!(hit(x, bottom), None);
        }
    }

    #[test]
    fn browsing_highlights_one_row_and_keeps_the_loaded_marker() {
        let mut retained = [0; PIXELS];
        let mut fresh = [0; PIXELS];
        let mut prior = None;
        for assigned in Instrument::ALL {
            for choice in Instrument::ALL {
                let view = View {
                    channel: 3,
                    assigned,
                    choice,
                    held: true,
                };
                view.draw(&mut Frame(&mut retained), prior);
                view.draw(&mut Frame(&mut fresh), None);
                assert!(retained == fresh);
                for (model, area) in rows() {
                    let top = usize::try_from(area.origin.y).expect("row top");
                    assert_eq!(
                        retained[top * 480 + 8] == rgb565(rack::LEVEL).into_storage(),
                        model == choice
                    );
                    assert_eq!(
                        retained[(top + 7) * 480 + 403] == rgb565(rack::INK).into_storage(),
                        model == assigned
                    );
                }
                prior = Some(view);
            }
        }
    }
}
