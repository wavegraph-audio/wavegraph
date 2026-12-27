//! The envelope banks replace the scope with the live contour.
pub(crate) use super::synth::fader_at;
use super::{
    Frame, ink, note_name,
    synth::{bounds, draw_fader, fader_hit, num},
};
use crate::{hoover::Page, poly::VOICES, scope::Trace};
use core::fmt::Write as _;
use heapless::String;
use wavegraph_hoover::{Hoover, Patch, controls::EnvelopePage};
use wavegraph_ui::{
    ColorScheme, Colorable, Point, Rect,
    embedded::rgb565,
    embedded_graphics::prelude::Point as Pixel,
    lettering::{GRID, HEADING, Mask},
};

const THEME: ColorScheme = Hoover::COLOR_SCHEME;
const DARK: u32 = 0x0D1017;
pub(crate) const SKY: u32 = 0x70C9FF;
const GREEN: u32 = THEME.selected.fill;
const PINK: u32 = 0xFF87AD;
const NUMBERS: [&str; 4] = ["1", "2", "3", "4"];
pub(super) const MINI: Mask<'static> =
    Mask::from_packed(28, 28, include_bytes!("../../assets/mini.raw"))
        .expect("28 x 28 vacuum mask");

/// Pinhead's square upright silhouette, drawn once when the panel opens.
/// The two-bit mask stores only coverage. Match its trim to the faders.
fn logo(f: &mut Frame<'_>) {
    const ICON: Mask<'static> =
        Mask::from_packed(56, 56, include_bytes!("../../assets/upright.raw"))
            .expect("56 x 56 vacuum mask");
    let colors = |fg| ink(rgb565(THEME.face), rgb565(fg));
    let white = colors(THEME.ink);
    let body = colors(SKY);
    let stripe = colors(PINK);
    // Lines perpendicular to the handle (one pixel right per two down)
    // have constant x + 2y. Clip the bag and its stripe to that axis.
    for y in 0..ICON.height() {
        for x in 0..ICON.width() {
            let coverage = ICON.coverage(x, y);
            if coverage != 0 {
                let color = match x + 2 * y {
                    78..89 => stripe,
                    56..112 => body,
                    _ => white,
                };
                f.rect(4 + num(x), 38 + num(y), 1, 1, color[usize::from(coverage)]);
            }
        }
    }
    let shade = 0x303751;
    f.fill(39, 88, 18, 2, shade);
    for x in [35, 51] {
        f.fill(x - 2, 89, 5, 3, shade);
        f.fill(x - 1, 88, 3, 5, shade);
        f.fill(x, 90, 1, 1, SKY);
    }
    f.text(Pixel::new(65, 42), "HOOVER", HEADING, 2, white);
    f.fill(65, 70, 86, 4, THEME.accent);
    f.fill(65, 75, 86, 2, SKY);
    f.label(65, 81, "POLYPHONIC", HEADING, THEME.face, SKY);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hit {
    Page(Page),
    Preset(u8),
    Fader(usize),
}

fn preset(i: usize) -> Rect {
    bounds(334 + num(i) * 36, 36, 32, 32)
}
fn tab(i: usize) -> Rect {
    bounds(2 + num(i) * 96, 136, 92, 30)
}

pub(crate) fn hit(x: i32, y: i32) -> Option<Hit> {
    let p = Point::new(x, y);
    for i in 0..Patch::PRESETS.len() {
        if preset(i).contains(p) {
            return Some(Hit::Preset(u8::try_from(i).expect("four presets")));
        }
    }
    for (i, page) in Page::ALL.into_iter().enumerate() {
        if tab(i).contains(p) {
            return Some(Hit::Page(page));
        }
    }
    fader_hit(x, y).map(Hit::Fader)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct View {
    pub(super) patch: Patch,
    pub(super) page: Page,
    pub(super) preset: u8,
    pub(super) notes: [Option<u8>; VOICES],
}

impl View {
    pub(super) fn shows_scope(self) -> bool {
        !matches!(
            self.page,
            Page::Edit(EnvelopePage::Times | EnvelopePage::Levels)
        )
    }

    pub(super) fn draw(
        self,
        f: &mut Frame<'_>,
        previous: Option<Self>,
        trace: &Trace,
        new_sweep: bool,
    ) {
        if previous.is_none() {
            f.fill(0, 32, 480, 250, THEME.face);
            logo(f);
        }
        if previous.is_none_or(|v| v.preset != self.preset) {
            f.fill(159, 36, 171, 32, GREEN);
            f.fill(165, 43, 18, 18, DARK);
            f.center(174, 46, "B", HEADING, DARK, GREEN);
            f.center(
                256,
                44,
                Patch::PRESETS[usize::from(self.preset)].0,
                GRID,
                GREEN,
                DARK,
            );
            for (i, n) in NUMBERS.into_iter().enumerate() {
                let r = preset(i);
                let Point { x, y } = r.origin;
                let selected = i == usize::from(self.preset);
                let bg = if selected { THEME.ink } else { 0x47516C };
                f.rect(x, y, r.width, r.height, rgb565(bg));
                f.fill(x + 9, y + 4, 14, 4, if selected { 0xFF432A } else { DARK });
                f.center(
                    x + 16,
                    y + 12,
                    n,
                    GRID,
                    bg,
                    if selected { DARK } else { THEME.ink },
                );
            }
        }
        for (i, pitch) in self.notes.into_iter().enumerate() {
            if previous.is_some_and(|v| v.notes[i] == pitch) {
                continue;
            }
            let x = 3 + 26 * num(i);
            f.fill(x, 102, 24, 28, DARK);
            let (lamp, fg) = if pitch.is_some() {
                (0xFF593C, THEME.ink)
            } else {
                (0x693039, 0x99A1BB)
            };
            f.fill(x + 4, 106, 16, 4, lamp);
            f.center(
                x + 12,
                115,
                note_name(pitch, &mut [0; 4]),
                wavegraph_ui::lettering::LEGEND,
                DARK,
                fg,
            );
        }
        if previous.is_none_or(|v| v.page != self.page) {
            for (i, page) in Page::ALL.into_iter().enumerate() {
                let area = tab(i);
                let Point { x, y } = area.origin;
                let selected = self.page == page;
                let (bg, fg) = if selected {
                    (SKY, DARK)
                } else {
                    (THEME.surface, THEME.ink)
                };
                f.rect(x, y, area.width, area.height, rgb565(bg));
                f.fill(x, y, 92, 2, if selected { GREEN } else { THEME.accent });
                f.center(
                    x + 46,
                    y + 9,
                    ["MAIN", "ENV TIME", "ENV LEVEL", "DCO", "MOD"][i],
                    HEADING,
                    bg,
                    fg,
                );
            }
        }
        for i in 0..4 {
            let pos = self.page.position(self.patch, i);
            if previous.is_some_and(|v| v.page == self.page && v.page.position(v.patch, i) == pos) {
                continue;
            }
            let labels = match self.page {
                Page::Main => ["CUTOFF", "PITCH ENV", "PWM", "CHORUS"],
                Page::Edit(EnvelopePage::Times) => ["T1", "T2", "T3", "T4"],
                Page::Edit(EnvelopePage::Levels) => ["L1", "L2", "L3", "RESONANCE"],
                Page::Edit(EnvelopePage::Dco) => ["PULSE", "SAW", "SUB WAVE", "SUB LEVEL"],
                Page::Edit(EnvelopePage::Tone) => ["HPF", "VCF ENV", "PWM RATE", "NOISE"],
            };
            let mut value = String::<3>::new();
            write!(value, "{}", pos.0).expect("byte");
            let theme = ColorScheme {
                surface: 0x292D3B,
                muted: 0xAFB9D1,
                ..THEME
            };
            draw_fader(
                f,
                i,
                theme,
                [SKY, PINK, GREEN, THEME.ink][i],
                0x717990,
                labels[i],
                Some(pos),
                &value,
            );
        }
        if previous.is_none_or(|v| {
            self.shows_scope() != v.shows_scope()
                || if self.shows_scope() {
                    new_sweep
                } else {
                    self.patch != v.patch
                }
        }) {
            self.scope(f, trace);
        }
    }

    fn scope(self, f: &mut Frame<'_>, trace: &Trace) {
        f.fill(159, 74, 317, 56, DARK);
        for x in (173..476).step_by(32) {
            f.fill(x, 74, 1, 56, THEME.scope.grid);
        }
        for y in [86, 102, 118] {
            f.fill(159, y, 317, 1, THEME.scope.grid);
        }
        if self.shows_scope() {
            let point = |i: usize| {
                (
                    161 + num(i) * 312 / num(trace.len() - 1),
                    102 - i32::from(trace[i]) * 25 / 127,
                )
            };
            for i in 1..trace.len() {
                let (x, y) = point(i - 1);
                let (nx, ny) = point(i);
                f.stroke(x, y, nx, ny, GREEN);
            }
        } else {
            let segments = self.patch.display_segments();
            let total = num(segments.iter().map(|s| s.0).sum());
            let (mut x, mut y, mut time) = (165, 124, 0);
            for (duration, level) in segments {
                time += num(duration);
                let nx = 165 + 304 * time / total;
                let ny = 124 - 44 * i32::from(level) / 127;
                f.stroke(x, y, nx, ny, GREEN);
                f.fill(nx - 2, ny - 2, 5, 5, THEME.ink);
                (x, y) = (nx, ny);
            }
        }
    }
}
