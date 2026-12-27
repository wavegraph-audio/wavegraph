//! The pickup reports the six sounding keys. Only a panel change repaints
//! the lacquer, binding, wordmark, and pickguard. A new audio sweep stays
//! inside the glass and a moving knob only repaints its own control.
use super::{Frame, note_name, synth::num};
use crate::{guitar::Page, poly::VOICES, scope::Trace};
use core::fmt::Write as _;
use heapless::String;
use wavegraph_core::Preset as _;
use wavegraph_guitar::{PRESETS, Params, parameter};
use wavegraph_ui::{
    ChromeKnob, Point, Rect,
    embedded::rgb565,
    embedded_graphics::pixelcolor::IntoStorage,
    lettering::{GRID, HEADING},
};

const NAVY: u32 = 0x091638;
const PEARL: u32 = 0xF6F4ED;
const BLUE: u32 = 0x0959E6;
const MINT: u32 = 0x58FFD2;
const ICE: u32 = 0x72EFFF;
const GLASS: u32 = 0x051329;
const PICKUP: u32 = 0x090F1A;
const PRESET: Rect = Rect {
    origin: Point::new(19, 66),
    width: 150,
    height: 27,
};
const KNOB_Y: i32 = 219;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Hit {
    Preset,
    Page(Page),
    Knob(usize),
}

fn bounds(x: i32, y: i32, w: i32, h: i32) -> Rect {
    super::synth::bounds(
        x,
        y,
        u32::try_from(w).expect("panel width"),
        u32::try_from(h).expect("panel height"),
    )
}

fn tab(page: Page) -> Rect {
    bounds(if page == Page::Wave { 220 } else { 322 }, 124, 98, 25)
}

fn knob(i: usize) -> ChromeKnob {
    ChromeKnob {
        center: Point::new(66 + 116 * num(i), KNOB_Y),
        ink: NAVY,
        accent: BLUE,
        track: 0xCAD3DE,
    }
}

pub(crate) fn hit(x: i32, y: i32) -> Option<Hit> {
    let p = Point::new(x, y);
    if PRESET.contains(p) {
        return Some(Hit::Preset);
    }
    for page in [Page::Wave, Page::Bend] {
        if tab(page).contains(p) {
            return Some(Hit::Page(page));
        }
    }
    (0..4)
        .find(|&i| {
            let c = knob(i).center;
            // Leave a generous target beyond the engraved scale.
            c.x.abs_diff(x) < 54 && c.y.abs_diff(y) < 54
        })
        .map(Hit::Knob)
}

// Symmetric corner insets for a rounded rectangle. The radii are fixed
// in panel pixels and the squared distance fits in a signed word.
fn inset(y: i32, height: i32, radius: i32) -> i32 {
    let dy = (radius - y.min(height - 1 - y)).max(0);
    let mut dx = radius;
    while dx * dx + dy * dy > radius * radius {
        dx -= 1;
    }
    radius - dx
}

fn rounded(f: &mut Frame<'_>, area: Rect, radius: i32, color: u32) {
    let w = i32::try_from(area.width).expect("panel width");
    let h = i32::try_from(area.height).expect("panel height");
    for y in 0..h {
        let margin = inset(y, h, radius);
        f.fill(
            area.origin.x + margin,
            area.origin.y + y,
            w - 2 * margin,
            1,
            color,
        );
    }
}

fn screw(f: &mut Frame<'_>, x: i32, y: i32) {
    rounded(f, bounds(x - 4, y - 4, 9, 9), 3, 0x83858B);
    rounded(f, bounds(x - 3, y - 3, 7, 7), 2, 0xE3E6E6);
    f.fill(x - 2, y, 5, 1, 0x424854);
    f.fill(x, y - 2, 1, 5, 0x424854);
}

// The two distant glints run along the upper binding and pickguard. A
// repeatable blue dither stops the highlights banding on a 5:6:5 panel.
fn lacquer(x: i32, y: i32, edge: i32) -> u32 {
    let gloss = (142 - (x - 174 + 3 * (y - 36)).abs() - 10 * (y - 36)).max(0);
    let glint = (62 - 5 * (edge - y) - (x - 367).abs() / 3).max(0);
    let grain = ((x * 37 + y * 53 + x * y * 11) & 15) - 8;
    let light = (58 - (y - 36) / 3 - (x - 206).abs() / 9 + grain + glint).max(0);
    let channel = |v: i32| u32::try_from(v.clamp(0, 255)).expect("byte");
    (channel(3 + gloss / 2 + glint / 3) << 16)
        | (channel(14 + light + gloss) << 8)
        | channel(84 + light * 2 + gloss)
}

fn plate(f: &mut Frame<'_>) {
    f.fill(0, 32, 480, 250, 0x0E141C);
    for (i, color) in [0x8696A9, 0xFFFFFF, 0x485571, 0x9FBFDE]
        .into_iter()
        .enumerate()
    {
        let d = num(i);
        rounded(
            f,
            bounds(d, 32 + d, 480 - 2 * d, 250 - 2 * d),
            19 - d,
            color,
        );
    }
    rounded(f, bounds(4, 36, 472, 242), 15, PEARL);
    // The guard sweeps up from the bass side and dips under the tabs.
    // Sample its edge once per column. Below the curve the plain ivory
    // surface allows labels to be replaced without rebuilding the body.
    let guard: [i32; 472] = core::array::from_fn(|i| {
        let x = num(i);
        149 + (104 - x).max(0).pow(3) / 56_000 + (x - 105).clamp(0, 230).pow(2) / 4400
            - (x - 340).max(0).pow(2) / 790
    });
    for (j, row) in
        f.0.as_chunks_mut::<480>()
            .0
            .iter_mut()
            .enumerate()
            .skip(36)
            .take(154)
    {
        let y = num(j);
        let margin = usize::try_from(inset(y - 36, 242, 15)).expect("inset");
        for (i, &edge) in guard.iter().enumerate().take(472 - margin).skip(margin) {
            let color = match edge - y {
                0 => 0xFFFFFF,
                1 => 0x455370,
                2 => 0x84DAFF,
                3.. => lacquer(num(i), y, edge),
                _ => continue,
            };
            row[i + 4] = rgb565(color).into_storage();
        }
    }
    for (x, y) in [(16, 198), (465, 159), (18, 262), (461, 262)] {
        screw(f, x, y);
    }
    // Shear the rack's wide lettering to give the badge a forward slant.
    for (i, byte) in b"GUITAR".iter().copied().enumerate() {
        let glyph = GRID.glyph(byte);
        for y in 0..glyph.height() {
            for x in 0..glyph.width() {
                if glyph.coverage(x, y) >= 2 {
                    f.fill(
                        17 + num(i) * 24 + 2 * num(x) + (15 - num(y)) / 2,
                        40 + num(y) * 3 / 2,
                        3,
                        2,
                        0xFFFFFF,
                    );
                }
            }
        }
    }
    // Single-coil surround and the recessed glass of the oscilloscope.
    for (d, color) in [(0, NAVY), (1, 0xE6F1FD), (2, 0x7F909E), (3, PICKUP)] {
        rounded(
            f,
            bounds(8 + d, 97 + d, 178 - d * 2, 31 - d * 2),
            15 - d,
            color,
        );
        rounded(
            f,
            bounds(192 + d, 41 + d, 278 - d * 2, 80 - d * 2),
            11 - d,
            color,
        );
    }
    for x in [18, 175] {
        screw(f, x, 112);
    }
}

fn pole(f: &mut Frame<'_>, i: usize, note: Option<u8>) {
    let x = 34 + 25 * num(i);
    let active = note.is_some();
    for (radius, color) in [
        (10, if active { 0x065F79 } else { PICKUP }),
        (8, if active { ICE } else { 0x394357 }),
        (6, NAVY),
        (5, if active { 0xCED6DD } else { 0x727888 }),
    ] {
        rounded(
            f,
            bounds(x - radius, 112 - radius, 2 * radius + 1, 2 * radius + 1),
            radius,
            color,
        );
    }
    f.fill(x - 2, 108, 5, 1, if active { 0xFFFFFF } else { 0xADB7C5 });
    f.fill(x - 2, 116, 5, 1, 0x575967);
    const BED: u32 = 0x08246C;
    f.fill(x - 12, 130, 25, 14, BED);
    let mut buffer = [0; 4];
    let name = note_name(note, &mut buffer);
    f.center(
        x,
        131,
        name,
        if name.len() <= 3 {
            HEADING
        } else {
            wavegraph_ui::lettering::LEGEND
        },
        BED,
        if active { ICE } else { 0x7894C2 },
    );
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct View {
    pub(super) params: Params,
    pub(super) page: Page,
    pub(super) preset: u8,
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
            plate(f);
        }
        let preset = &PRESETS[usize::from(self.preset)];
        if previous.is_none_or(|v| {
            v.preset != self.preset || (v.params == preset.params) != (self.params == preset.params)
        }) {
            let Point { x, y } = PRESET.origin;
            rounded(f, PRESET, 3, PEARL);
            f.fill(x + 1, y + 1, 24, 25, 0x83EABB);
            f.center(x + 13, y + 5, "B", GRID, 0x83EABB, NAVY);
            f.label(x + 34, y + 5, preset.name(), GRID, PEARL, NAVY);
            if self.params != preset.params {
                f.fill(x + 108, y + 10, 6, 6, BLUE);
            }
            for i in 0..6 {
                f.fill(x + 128 + i, y + 11 + i, 12 - 2 * i, 1, NAVY);
            }
        }
        for (i, note) in self.notes.into_iter().enumerate() {
            if previous.is_none_or(|v| v.notes[i] != note) {
                pole(f, i, note);
            }
        }
        let page_changed = previous.is_none_or(|v| v.page != self.page);
        if page_changed {
            for (page, text) in [(Page::Wave, "WAVE"), (Page::Bend, "BEND")] {
                let r = tab(page);
                let p = r.origin;
                let (bg, fg) = if page == self.page {
                    (0x78DAFD, NAVY)
                } else {
                    (0x112959, PEARL)
                };
                rounded(f, r, 3, 0xB4CCE7);
                rounded(f, bounds(p.x + 1, p.y + 1, 96, 23), 2, bg);
                f.center(r.center().x, p.y + 4, text, GRID, bg, fg);
            }
        }
        if page_changed
            || match self.page {
                Page::Wave => new_sweep,
                Page::Bend => previous.is_none_or(|v| v.params.bend != self.params.bend),
            }
        {
            self.plot(f, trace);
        }
        for i in 0..4 {
            let k = knob(i);
            let x = k.center.x;
            let param = self.page.parameter(i);
            if page_changed {
                let mut label = String::<10>::new();
                write!(label, "{} {}", i + 1, param.label).expect("control name");
                f.fill(x - 48, 163, 96, 17, PEARL);
                f.center(x, 163, &label, GRID, PEARL, NAVY);
            }
            let value = self.page.value(self.params, i);
            if !page_changed && previous.is_some_and(|v| v.page.value(v.params, i) == value) {
                continue;
            }
            let (pos, max) = self.page.position(self.params, i);
            k.draw(pos, max, |p, rgb| f.fill(p.x, p.y, 1, 1, rgb));
            let mut text = String::<10>::new();
            if param.id == parameter::DEPTH && value > 0 {
                text.push('+').expect("sign");
            }
            write!(text, "{value} {}", param.unit).expect("reading");
            f.fill(x - 45, 252, 90, 17, PEARL);
            f.center(x, 252, &text, GRID, PEARL, NAVY);
        }
    }

    fn plot(self, f: &mut Frame<'_>, trace: &Trace) {
        f.fill(198, 46, 266, 70, GLASS);
        for x in (209..464).step_by(27) {
            f.fill(x, 46, 1, 70, 0x13345E);
        }
        for y in [55, 68, 81, 94, 107] {
            f.fill(198, y, 266, 1, if y == 81 { 0x30507B } else { 0x13345E });
        }
        match self.page {
            Page::Wave => {
                let mut prev = (199, 81 - i32::from(trace[0]) * 32 / 127);
                for (i, &sample) in trace.iter().enumerate().skip(1) {
                    let x = 199 + num(i) * 263 / num(trace.len() - 1);
                    let y = 81 - i32::from(sample) * 32 / 127;
                    f.stroke(prev.0, prev.1, x, y, MINT);
                    prev = (x, y);
                }
            }
            Page::Bend => {
                let bend = self.params.bend;
                let mut text = String::<10>::new();
                write!(text, "{:+} st", bend.depth).expect("bend interval");
                f.label(203, 50, &text, HEADING, GLASS, ICE);
                // Ask the instrument for the very same per-pick pitch curve.
                // Keep both bend directions in view with a two-semitone minimum.
                let curve = bend.curve();
                let scale = 26.0 / f32::from(bend.depth.unsigned_abs().max(2));
                let mut prev = (204, 81);
                for i in 1..=251_u16 {
                    let x = 204 + i32::from(i);
                    #[allow(clippy::cast_possible_truncation, reason = "bounded to 26 pixels")]
                    let y = 81 - (curve(f32::from(i) / 251.) * scale) as i32;
                    f.stroke(prev.0, prev.1, x, y, MINT);
                    prev = (x, y);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::PIXELS;

    #[test]
    fn each_dial_and_tab_selects_its_own_control() {
        for i in 0..4 {
            let Point { x, y } = knob(i).center;
            assert_eq!(hit(x, y), Some(Hit::Knob(i)));
            assert_eq!(hit(x + 53, y + 53), Some(Hit::Knob(i)));
            assert_eq!(hit(x + 54, y), None);
        }
        for page in [Page::Wave, Page::Bend] {
            let Point { x, y } = tab(page).center();
            assert_eq!(hit(x, y), Some(Hit::Page(page)));
        }
        assert_eq!(hit(10, 112), None);
    }

    #[test]
    fn drawing_over_old_keys_and_bend_curves_matches_a_fresh_panel() {
        let trace = [83; crate::scope::WIDTH];
        let mut previous = None;
        let mut retained = [0; PIXELS];
        let mut fresh = [0; PIXELS];
        let mut view = View {
            params: Params::NINE_PM,
            page: Page::Wave,
            preset: 0,
            notes: [None; VOICES],
        };
        for step in 0..7 {
            match step {
                1 => {
                    view.notes = [1, 42, 55, 64, 76, 127].map(Some);
                    view.params.bend.depth = 12;
                }
                2 => view.page = Page::Bend,
                3 => {
                    view.notes = [None; VOICES];
                    view.params.bend.depth = -12;
                    view.params.bend.hold_ms = 1000;
                }
                4 => {
                    view.params = Params::BASS;
                    view.preset = 2;
                }
                5 => view.page = Page::Wave,
                6 => view.params.bend.return_ms = 1,
                _ => {}
            }
            view.draw(&mut Frame(&mut retained), previous, &trace, false);
            view.draw(&mut Frame(&mut fresh), None, &trace, true);
            assert!(retained == fresh, "stale pixels at step {step}");
            previous = Some(view);
        }
    }
}
