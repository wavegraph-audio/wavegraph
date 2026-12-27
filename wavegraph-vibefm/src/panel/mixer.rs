//! Four channel strips aligned with the VIBE host's encoder drag columns.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Four 115-pixel strips and their seven-bit controls fit in screen coordinates"
)]

use super::{Frame, ink, scheme};
use crate::instrument::Instrument;
use wavegraph_ui::{
    Embedded, Led, Paint,
    embedded::rgb565,
    embedded_graphics::{pixelcolor::Rgb565, prelude::Point},
    lettering::{GRID, HEADING},
    palette::rack,
};

const LEFT: i32 = 10;
const WIDTH: i32 = 115;
const TOP: i32 = 32;
const FADER_TOP: i32 = 82;
const FADER_BOTTOM: i32 = FADER_TOP + 127;
const MUTE_TOP: i32 = 245;
const BOTTOM: i32 = 282;
const NUMBERS: [&str; 4] = ["1", "2", "3", "4"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Select(usize),
    Level(usize, u8),
    Mute(usize),
}

/// Shared by the strip controls and their touch targets.
pub(crate) fn hit(x: i32, y: i32) -> Option<Action> {
    if !(LEFT..LEFT + 4 * WIDTH).contains(&x) || !(TOP..BOTTOM).contains(&y) {
        return None;
    }
    let column = usize::try_from((x - LEFT) / WIDTH).ok()?;
    let local = (x - LEFT) % WIDTH;
    Some(
        if (MUTE_TOP..BOTTOM - 4).contains(&y) && (5..WIDTH - 5).contains(&local) {
            Action::Mute(column)
        } else if (FADER_TOP - 6..=FADER_BOTTOM + 6).contains(&y) && (10..68).contains(&local) {
            Action::Level(column, fader_level(y))
        } else {
            Action::Select(column)
        },
    )
}

/// Absolute drag value, including when the finger passes a track endpoint.
pub(crate) fn fader_level(y: i32) -> u8 {
    u8::try_from(FADER_BOTTOM - y.clamp(FADER_TOP, FADER_BOTTOM)).expect("seven-bit fader")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct View {
    pub(crate) assignments: [Instrument; 4],
    pub(crate) levels: [u8; 4],
    pub(crate) muted: [bool; 4],
    pub(crate) peaks: [u8; 4],
    pub(crate) channel: usize,
}

impl View {
    /// Pass no previous snapshot after navigation or when restoring an overlay.
    pub(crate) fn draw(&self, frame: &mut Frame<'_>, previous: Option<&Self>) {
        if previous.is_none() {
            frame.rect(0, TOP, 480, 250, rgb565(rack::BACK));
        }
        for (index, x) in [LEFT, LEFT + WIDTH, LEFT + 2 * WIDTH, LEFT + 3 * WIDTH]
            .into_iter()
            .enumerate()
        {
            let selected = self.channel == index;
            let old_selected = previous.map(|v| v.channel == index);
            let paper = rgb565(if selected {
                rack::SELECTED_PLATE
            } else {
                rack::PLATE
            });
            let instrument = self.assignments[index];
            let fresh = old_selected != Some(selected)
                || previous.is_some_and(|v| v.assignments[index] != instrument);
            if fresh {
                frame.rect(x, TOP, 113, 250, paper);
                let colors = scheme(instrument).to_rgb565();
                let face = colors.face;
                let print = ink(face, colors.ink);
                frame.rect(x, TOP, 113, 33, face);
                frame.text(Point::new(x + 5, TOP + 8), NUMBERS[index], GRID, 1, print);
                frame.text(
                    Point::new(x + 27, TOP + 9),
                    instrument.name(),
                    HEADING,
                    1,
                    print,
                );
                if instrument == Instrument::Hoover {
                    frame.mask(Point::new(x + 79, TOP + 2), super::hoover::MINI, 1, print);
                }
                frame.rect(
                    x,
                    TOP + 33,
                    113,
                    3,
                    if selected {
                        rgb565(rack::LEVEL)
                    } else {
                        rgb565(rack::EDGE)
                    },
                );
            }
            if fresh || previous.is_some_and(|v| v.levels[index] != self.levels[index]) {
                draw_fader(frame, x, paper, self.levels[index]);
            }
            if fresh
                || previous.is_some_and(|v| {
                    meter_segments(v.peaks[index]) != meter_segments(self.peaks[index])
                })
            {
                draw_meter(frame, x, self.peaks[index]);
            }
            if fresh || previous.is_some_and(|v| v.muted[index] != self.muted[index]) {
                draw_mute(frame, x, self.muted[index]);
            }
        }
    }
}

fn draw_fader(frame: &mut Frame<'_>, x: i32, paper: Rgb565, level: u8) {
    let value = level.min(127);
    frame.rect(x + 8, FADER_TOP - 7, 62, 142, paper);
    let edge = rgb565(rack::EDGE);
    for tick in 0..=8 {
        let y = FADER_BOTTOM - 127 * tick / 8;
        let length = if tick % 4 == 0 { 12 } else { 7 };
        frame.rect(x + 13, y, length, 1, edge);
    }
    frame.rect(x + 42, FADER_TOP, 5, 128, rgb565(rack::INK));
    let y = FADER_BOTTOM - i32::from(value);
    frame.rect(x + 26, y - 6, 37, 13, rgb565(rack::INK));
    frame.rect(x + 27, y - 5, 35, 10, rgb565(rack::MUTED));
    frame.rect(x + 28, y, 33, 2, rgb565(rack::INK));

    // Gain is linear. Reserve four glyphs so lowering 100% clears the old digit.
    let percent = (u16::from(value) * 100 + 63) / 127;
    let mut label = *b"   %";
    for (position, divisor) in [100, 10, 1].into_iter().enumerate() {
        if percent >= divisor || divisor == 1 {
            label[position] = b'0' + u8::try_from(percent / divisor % 10).expect("decimal digit");
        }
    }
    frame.rect(x + 18, 222, 49, 17, paper);
    frame.text(
        Point::new(x + 18, 222),
        core::str::from_utf8(&label).expect("ASCII gain"),
        GRID,
        1,
        ink(paper, rgb565(rack::TEXT)),
    );
}

fn meter_segments(peak: u8) -> u16 {
    (u16::from(peak.min(127)) * 16).div_ceil(127)
}

fn draw_meter(frame: &mut Frame<'_>, x: i32, peak: u8) {
    let segments = meter_segments(peak);
    for segment in 0..16 {
        let color = if segment >= segments {
            rack::BACK
        } else {
            match segment {
                15 => rack::PEAK,
                12.. => rack::HOT,
                _ => rack::LEVEL,
            }
        };
        let led = Led {
            origin: wavegraph_ui::Point::new(x + 79, FADER_BOTTOM - i32::from(segment) * 8 - 5),
            width: 22,
            rim: rgb565(rack::INK),
            lens: rgb565(color),
            core: None,
        };
        let Ok(()) = led.paint(&mut Embedded::new(&mut *frame));
    }
}

fn draw_mute(frame: &mut Frame<'_>, x: i32, muted: bool) {
    let (background, foreground, label) = if muted {
        (rack::PEAK, rack::INK, "MUTED")
    } else {
        (rack::EDGE, rack::TEXT, "MUTE")
    };
    let key = rgb565(background);
    frame.rect(x + 5, MUTE_TOP, 105, 33, key);
    let width = i32::try_from(HEADING.width() * label.len()).expect("mute key label width");
    frame.text(
        Point::new(x + (WIDTH - width) / 2, MUTE_TOP + 10),
        label,
        HEADING,
        1,
        ink(key, rgb565(foreground)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::PIXELS;

    #[test]
    fn moving_faders_and_falling_meters_restore_the_strip() {
        let initial = View {
            assignments: Instrument::DEFAULTS,
            levels: [127, 83, 64, 24],
            peaks: [120, 0, 48, 60],
            muted: [false; 4],
            channel: 0,
        };
        let next = View {
            assignments: [Instrument::Tr909; 4],
            levels: [127, 0, 32, 24],
            peaks: [0, 0, 48, 25],
            muted: [false, true, false, false],
            channel: 2,
        };
        let mut retained = [0; PIXELS];
        initial.draw(&mut Frame(&mut retained), None);
        next.draw(&mut Frame(&mut retained), Some(&initial));
        let mut fresh = [0; PIXELS];
        next.draw(&mut Frame(&mut fresh), None);
        assert_eq!(retained.as_slice(), fresh.as_slice());
    }

    #[test]
    fn touch_matches_host_columns_and_fader_endpoints() {
        for (channel, x) in [10, 125, 240, 355].into_iter().enumerate() {
            assert_eq!(hit(x + 42, FADER_TOP), Some(Action::Level(channel, 127)));
            assert_eq!(hit(x + 42, FADER_BOTTOM), Some(Action::Level(channel, 0)));
            assert_eq!(hit(x + 40, MUTE_TOP + 1), Some(Action::Mute(channel)));
            assert_eq!(hit(x + 114, TOP), Some(Action::Select(channel)));
        }
        assert_eq!(hit(300, BOTTOM), None);
        assert_eq!(hit(470, TOP), None);
    }
}
