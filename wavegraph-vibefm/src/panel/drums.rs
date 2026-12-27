//! Landscape drum editor. The six strips use the instrument's dry-outlet order.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Six voice strips and four dial columns lie on a fixed 480-pixel panel"
)]

use super::{Frame, ink};
use wavegraph_808::{Controls, Tr808, Voice as Voice808};
use wavegraph_909::{Tr909, Voice as Voice909};
use wavegraph_ui::{
    ColorScheme, Colorable, Dial, DialColors, Embedded, Led, Paint, dial_pointer,
    embedded::rgb565,
    embedded_graphics::{pixelcolor::Rgb565, prelude::Point},
    lettering::{self, HEADING, LEGEND},
    palette::{self, drums},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DrumPanel {
    pub(crate) model: usize,
    pub(crate) voice: usize,
    pub(crate) shape: [u8; 4],
    pub(crate) levels: [u8; 6],
    /// Ringing voices, including cymbal tails, in dry-outlet order.
    pub(crate) active: u8,
}

impl DrumPanel {
    pub(crate) const fn initial(model: usize) -> Self {
        Self {
            model,
            voice: 0,
            shape: if model == 2 {
                Controls::INITIAL.knobs()
            } else {
                [100, 100, 100, 0]
            },
            levels: [64; 6],
            active: 0,
        }
    }

    fn theme(&self) -> ColorScheme {
        if self.model == 2 {
            Tr808::COLOR_SCHEME
        } else {
            Tr909::COLOR_SCHEME
        }
    }

    /// Dial value and range in physical panel order.
    pub(crate) fn knob(&self, index: usize) -> (u8, u8) {
        if self.model == 2 {
            (self.shape[index], 127)
        } else if index == 3 {
            (self.levels[self.voice], 127)
        } else {
            (self.shape[index], 100)
        }
    }

    fn knob_label(&self, index: usize) -> &'static str {
        if self.model == 2 {
            Controls::LABELS[index]
        } else if index == 3 {
            "VOICE GAIN"
        } else {
            Tr909::DECAY_LABELS[index]
        }
    }
}

pub(crate) fn voice_label(model: usize, voice: usize) -> &'static str {
    if model == 2 {
        Voice808::ALL[voice].label()
    } else {
        Voice909::ALL[voice].label()
    }
}

const STRIP_LEFT: i32 = 3;
const STRIP_WIDTH: i32 = 79;
const FADER_INSET: i32 = 7;
const FADER_TRAVEL: i32 = 59;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Touch {
    Shape(usize),
    Gain { voice: usize, value: u8 },
    Pad(usize),
}

pub(crate) fn touch(x: i32, y: i32) -> Option<Touch> {
    if (0..480).contains(&x) && (80..171).contains(&y) {
        return Some(Touch::Shape(usize::try_from(x / 120).ok()?));
    }
    let offset = x.checked_sub(STRIP_LEFT)?;
    if !(0..6 * STRIP_WIDTH).contains(&offset) {
        return None;
    }
    let voice = usize::try_from(offset / STRIP_WIDTH).ok()?;
    match y {
        191..=242 => Some(Touch::Pad(voice)),
        246..=280 => Some(Touch::Gain {
            voice,
            value: gain_at(voice, x),
        }),
        _ => None,
    }
}

/// Follow the originally touched fader, including beyond its endpoints.
pub(crate) fn gain_at(voice: usize, x: i32) -> u8 {
    let left =
        STRIP_LEFT + i32::try_from(voice).expect("six voice strips") * STRIP_WIDTH + FADER_INSET;
    let distance = x.saturating_sub(left).clamp(0, FADER_TRAVEL);
    u8::try_from((distance * 127 + FADER_TRAVEL / 2) / FADER_TRAVEL).expect("seven-bit fader")
}

fn number(value: u8) -> [u8; 3] {
    [
        b'0' + value / 100,
        b'0' + value / 10 % 10,
        b'0' + value % 10,
    ]
}

fn label(frame: &mut Frame<'_>, at: Point, value: &str, paper: Rgb565, color: Rgb565) {
    frame.text(at, value, HEADING, 1, ink(paper, color));
}

fn dial(frame: &mut Frame<'_>, panel: &DrumPanel, index: usize) {
    let theme = panel.theme();
    let x = 120 * i32::try_from(index).expect("four columns");
    let face = rgb565(theme.face);
    let bed = rgb565(theme.surface);
    let print = rgb565(theme.ink);
    let accent = rgb565(theme.accent);
    frame.rect(x + 3, 80, 114, 90, bed);
    let name = panel.knob_label(index);
    let inset = (120 - 7 * i32::try_from(name.len()).expect("short dial label")) / 2;
    label(frame, Point::new(x + inset, 82), name, bed, print);
    let (value, max) = panel.knob(index);
    let dial = Dial {
        center: wavegraph_ui::Point::new(x + 60, 120),
        scale: 2,
        pointer: dial_pointer(value, max),
        colors: DialColors {
            shadow: face,
            skirt: rgb565(palette::rack::INK),
            bevel: rgb565(palette::rack::EDGE),
            cap: rgb565(palette::rack::PLATE),
            tick: print,
            pointer: rgb565(if panel.model == 2 {
                palette::TR808.accent
            } else {
                palette::TR909.accent
            }),
        },
    };
    let Ok(()) = dial.paint(&mut Embedded::new(&mut *frame));
    let digits = number(value);
    let readout = core::str::from_utf8(&digits).expect("ASCII number");
    label(frame, Point::new(x + 49, 150), readout, bed, accent);
    if max == 100 {
        label(frame, Point::new(x + 70, 150), "%", bed, print);
    }
}

fn pad(frame: &mut Frame<'_>, panel: &DrumPanel, slot: usize, x: i32) {
    let theme = panel.theme();
    let face = rgb565(theme.face);
    let (cap, print) = if panel.model == 2 {
        (Voice808::ALL[slot].key_color(), palette::rack::INK)
    } else {
        (palette::TR909.keys[slot % 2], theme.ink)
    };
    let cap = rgb565(cap);
    let print = rgb565(print);
    frame.rect(x, 191, 76, 51, face);
    frame.rect(x + 1, 193, 73, 49, rgb565(drums::RIM));
    frame.rect(x + 3, 195, 69, 42, cap);
    let name = voice_label(panel.model, slot);
    let inset = (75 - 7 * i32::try_from(name.len()).expect("short pad legend")) / 2;
    label(frame, Point::new(x + inset, 215), name, cap, print);
}

fn lamp(frame: &mut Frame<'_>, model: usize, x: i32, on: bool) {
    let (lens, core) = if model == 2 {
        (
            if on {
                drums::STRIKE_808
            } else {
                drums::OFF_808
            },
            None,
        )
    } else {
        let (lens, core) = if on {
            drums::STRIKE_909
        } else {
            drums::OFF_909
        };
        (lens, Some(rgb565(core)))
    };
    let Ok(()) = Led {
        origin: wavegraph_ui::Point::new(x + 25, 203),
        width: 25,
        rim: rgb565(drums::RIM),
        lens: rgb565(lens),
        core,
    }
    .paint(&mut Embedded::new(&mut *frame));
}

fn fader(frame: &mut Frame<'_>, panel: &DrumPanel, slot: usize) {
    let theme = panel.theme();
    let x = STRIP_LEFT + STRIP_WIDTH * i32::try_from(slot).expect("six voices");
    let bed = rgb565(theme.surface);
    frame.rect(x + 1, 246, 73, 34, bed);
    let value = panel.levels[slot];
    let rail = x + FADER_INSET;
    frame.rect(rail, 258, 60, 3, rgb565(theme.muted));
    let thumb = i32::from(value) * FADER_TRAVEL / 127;
    frame.rect(rail + thumb - 2, 252, 5, 14, rgb565(theme.accent));
    let digits = number(value);
    frame.text(
        Point::new(x + 27, 268),
        core::str::from_utf8(&digits).expect("ASCII number"),
        LEGEND,
        1,
        ink(bed, rgb565(theme.ink)),
    );
}

pub(crate) fn draw(frame: &mut Frame<'_>, panel: &DrumPanel, previous: Option<&DrumPanel>) {
    let previous = previous.filter(|old| old.model == panel.model);
    let theme = panel.theme();
    if previous.is_none() {
        let face = rgb565(theme.face);
        let print = rgb565(theme.ink);
        let accent = rgb565(theme.accent);
        frame.rect(0, 32, 480, 250, face);
        let mark = if panel.model == 2 {
            lettering::TR808
        } else {
            lettering::TR909
        };
        frame.mask(Point::new(10, 39), mark, 1, ink(face, print));
        label(frame, Point::new(138, 52), "RHYTHM COMPOSER", face, print);
        frame.rect(0, 73, 480, 3, accent);
        frame.rect(0, 173, 480, 1, accent);
        label(frame, Point::new(8, 176), "VOICE / LEVEL", face, print);
        label(
            frame,
            Point::new(278, 176),
            "B SELECT   SHIFT+B GAIN",
            face,
            rgb565(theme.muted),
        );
    }
    for i in 0..4 {
        if previous.is_none_or(|old| old.knob(i) != panel.knob(i)) {
            dial(frame, panel, i);
        }
    }
    for i in 0..6 {
        let x = STRIP_LEFT + STRIP_WIDTH * i32::try_from(i).expect("six voice strips");
        if previous.is_none() {
            pad(frame, panel, i, x);
        }
        let selected = panel.voice == i;
        if previous.is_none_or(|old| (old.voice == i) != selected) {
            frame.rect(
                x + 5,
                238,
                65,
                3,
                rgb565(if selected { theme.accent } else { drums::RIM }),
            );
        }
        if previous.is_none_or(|old| (old.active ^ panel.active) & (1 << i) != 0) {
            lamp(frame, panel.model, x, panel.active & (1 << i) != 0);
        }
        if previous.is_none_or(|old| old.levels[i] != panel.levels[i]) {
            fader(frame, panel, i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::PIXELS;

    #[test]
    fn touch_uses_the_visible_pad_and_fader_bounds() {
        for i in 0..6 {
            let slot = usize::try_from(i).expect("six voices");
            let left = STRIP_LEFT + i * STRIP_WIDTH + FADER_INSET;
            assert_eq!(touch(left, 216), Some(Touch::Pad(slot)));
            assert_eq!(
                touch(left, 259),
                Some(Touch::Gain {
                    voice: slot,
                    value: 0
                })
            );
            assert_eq!(
                touch(left + FADER_TRAVEL, 259),
                Some(Touch::Gain {
                    voice: slot,
                    value: 127
                })
            );
        }
        assert_eq!(touch(350, 119), Some(Touch::Shape(2)));
        assert_eq!(touch(0, 241), None);
        assert_eq!(touch(78, 282), None);
    }

    #[test]
    fn repainting_a_voice_change_matches_entering_the_editor() {
        let mut retained = [0; PIXELS];
        let mut fresh = [0; PIXELS];
        for model in [2, 3] {
            let old = DrumPanel::initial(model);
            draw(&mut Frame(&mut retained), &old, None);
            let mut next = old;
            next.voice = 4;
            next.levels[4] = 20;
            next.shape[0] = 37;
            next.active = 1 << 5;
            draw(&mut Frame(&mut retained), &next, Some(&old));
            draw(&mut Frame(&mut fresh), &next, None);
            assert_eq!(retained.as_slice(), fresh.as_slice());
        }
    }
}
