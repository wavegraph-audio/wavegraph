//! The bright center trace is the triggered audio sweep. Six dim echoes
//! illustrate how the side saws spread. Only the glass follows audio blocks.
use super::{
    Frame,
    synth::{bounds, draw_fader, envelope, fader_hit, num},
};
use crate::{poly::VOICES, scope::Trace, supersaw::Patch, synth::Page};
use wavegraph_supersaw::Supersaw;
use wavegraph_ui::{
    ChromeKnob, ColorScheme, Colorable, Point, Rect,
    lettering::{GRID, HEADING},
};

pub(super) const THEME: ColorScheme = Supersaw::COLOR_SCHEME;
const GOLD: u32 = THEME.accent;
const CYAN: u32 = THEME.scope.trace;
const DARK: u32 = THEME.scope.glass;
const WHITE: u32 = 0xF7FAFF;
const TABS: [(Page, &str); 3] = [
    (Page::Tone, "TONE"),
    (Page::Amp, "AMP ENV"),
    (Page::Filter, "FILTER ENV"),
];

pub(crate) enum Hit {
    Page(Page),
    Control(usize),
}

fn tab(i: usize) -> Rect {
    bounds(2 + 160 * num(i), 136, 156, 31)
}

fn knob(i: usize) -> ChromeKnob {
    ChromeKnob {
        center: Point::new(60 + 120 * num(i), 223),
        ink: 0x060D26,
        accent: CYAN,
        track: 0x5175B9,
    }
}

pub(crate) fn hit(x: i32, y: i32, page: Page) -> Option<Hit> {
    for (i, (page, _)) in TABS.into_iter().enumerate() {
        if tab(i).contains(Point::new(x, y)) {
            return Some(Hit::Page(page));
        }
    }
    if page == Page::Tone && x >= 240 {
        return (2..4)
            .find(|&i| {
                let c = knob(i).center;
                x.abs_diff(c.x) <= 49 && y.abs_diff(c.y) <= 38
            })
            .map(Hit::Control);
    }
    fader_hit(x, y).map(Hit::Control)
}

fn title(f: &mut Frame<'_>) {
    f.label(12, 37, "W A V E G R A P H", HEADING, THEME.face, WHITE);
    f.fill(137, 43, 56, 2, GOLD);
    // Shift every other scan line left to slant the rack lettering.
    for (i, byte) in b"SuperSaw".iter().copied().enumerate() {
        let glyph = GRID.glyph(byte);
        let ink = if i < 5 { WHITE } else { GOLD };
        for y in 0..glyph.height() {
            for x in 0..glyph.width() {
                if glyph.coverage(x, y) >= 2 {
                    let left = 6 + num(i) * 23 + 2 * num(x) + (15 - num(y)) / 2;
                    f.fill(left, 54 + num(y) * 2, 3, 2, ink);
                }
            }
        }
    }
    f.fill(9, 90, 181, 3, GOLD);
    f.label(142, 106, "POLY 6", HEADING, THEME.face, WHITE);
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct View {
    pub(super) patch: Patch,
    pub(super) page: Page,
    pub(super) notes: [Option<u8>; VOICES],
}

impl View {
    pub(super) fn draw(
        self,
        f: &mut Frame<'_>,
        previous: Option<Self>,
        trace: &Trace,
        new_sweep: bool,
    ) {
        if previous.is_none() {
            f.fill(0, 32, 480, 250, THEME.face);
            title(f);
        }
        if previous.is_none_or(|old| old.notes != self.notes) {
            for (i, note) in self.notes.into_iter().enumerate() {
                let color = if note.is_some() { GOLD } else { THEME.surface };
                f.fill(11 + 21 * num(i), 109, 16, 8, color);
            }
        }
        let changed = previous.is_none_or(|old| old.page != self.page);
        if changed {
            for (i, (page, label)) in TABS.into_iter().enumerate() {
                let key = tab(i);
                let colors = if self.page == page {
                    (THEME.selected.fill, DARK)
                } else {
                    (THEME.surface, WHITE)
                };
                let x = key.origin.x;
                f.fill(x, key.origin.y, 156, 31, colors.0);
                f.center(x + 78, 144, label, GRID, colors.0, colors.1);
            }
        }
        if changed || new_sweep || previous.is_none_or(|old| old.patch != self.patch) {
            self.glass(f, trace);
        }
        for i in 0..4 {
            if changed
                || previous.is_none_or(|old| {
                    old.patch != self.patch
                        && (old.value(i) != self.value(i)
                            || old.patch.value(self.page, i) != self.patch.value(self.page, i))
                })
            {
                self.control(f, i);
            }
        }
    }

    fn value(self, i: usize) -> (u8, u8) {
        self.patch.position(self.page, i)
    }

    fn control(self, f: &mut Frame<'_>, i: usize) {
        let tone = self.page == Page::Tone;
        let label = if tone {
            ["DETUNE", "MIX", "CUTOFF", "RESO"][i]
        } else {
            ["ATTACK", "DECAY", "SUSTAIN", "RELEASE"][i]
        };
        let value = self.patch.value(self.page, i);
        let (pos, max) = self.value(i);
        if tone && i >= 2 {
            let k = knob(i);
            let x = k.center.x;
            f.fill(x - 58, 171, 116, 110, THEME.surface);
            f.fill(x - 58, 171, 116, 2, CYAN);
            f.fill(x - 53, 175, 15, 14, CYAN);
            let id = if i == 2 { "3" } else { "4" };
            f.center(x - 45, 175, id, HEADING, CYAN, DARK);
            f.center(x + 8, 175, label, HEADING, THEME.surface, WHITE);
            k.draw(pos, max, |p, rgb| f.fill(p.x, p.y, 1, 1, rgb));
            f.center(x, 262, &value, GRID, THEME.surface, CYAN);
        } else {
            let color = if self.page == Page::Filter {
                CYAN
            } else {
                GOLD
            };
            draw_fader(
                f,
                i,
                THEME,
                color,
                THEME.muted,
                label,
                Some((pos, max)),
                &value,
            );
        }
    }

    fn glass(self, f: &mut Frame<'_>, trace: &Trace) {
        f.fill(201, 37, 274, 94, DARK);
        for x in (209..475).step_by(16) {
            f.fill(x, 37, 1, 94, THEME.scope.grid);
        }
        for y in (44..131).step_by(10) {
            f.fill(201, y, 274, 1, THEME.scope.grid);
        }
        if self.page != Page::Tone {
            envelope(f, self.patch.envelope(self.page), 201, 274, 121, THEME);
            return;
        }
        // A visual echo fans out from the trigger. At full detune the
        // outer pair ends six pixels either side of the measured trace.
        // Mix raises the brightness of the echoes. No oscillator taps or
        // extra work on the audio thread are needed for the display.
        let detune = i32::from(self.value(0).0);
        let mix = u32::from(self.value(1).0);
        let echo = 0x102C78 + (mix * 108 / 127) * 0x101;
        for side in [-3, 3, -2, 2, -1, 1, 0] {
            let color = if side == 0 { CYAN } else { echo };
            let mut prev = None;
            for (i, &sample) in trace.iter().enumerate() {
                let dx = num(i) * 2;
                let offset = side * detune * dx / (127 * 127);
                let x = 210 + dx + offset;
                let y = 84 - i32::from(sample) * 40 / 127;
                if let Some((a, b)) = prev {
                    f.stroke(a, b, x, y, color);
                }
                prev = Some((x, y));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{panel::PIXELS, scope::FLAT};

    #[test]
    fn changing_presets_pages_and_voice_lamps_matches_a_fresh_draw() {
        let mut retained = [0; PIXELS];
        let mut fresh = [0; PIXELS];
        let mut previous = None;
        let trace = core::array::from_fn(|i| if i % 2 == 0 { 124 } else { -124 });
        for (page, _) in TABS {
            for (_, patch) in Patch::PRESETS {
                let mut view = View {
                    page,
                    patch,
                    notes: [None; VOICES],
                };
                for wave in [&FLAT, &trace] {
                    view.draw(&mut Frame(&mut retained), previous, wave, true);
                    fresh.fill(0);
                    view.draw(&mut Frame(&mut fresh), None, wave, true);
                    assert!(retained == fresh, "stale pixels on {page:?}");
                    previous = Some(view);
                    view.notes = [Some(60); VOICES];
                }
            }
        }
    }
}
