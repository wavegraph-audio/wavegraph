//! The subtractive synths share four faders and a display. TONE shows
//! the post-amplifier sweep. Both envelope pages plot the contour being
//! edited, including the amp contour when the filter follows it. Polysynth
//! reserves the left column of the scope for six lamps and its chord switch.
use super::{Frame, ink, note_name};
use crate::{
    instrument::Instrument,
    poly::VOICES,
    scope::Trace,
    synth::{Page, Patch},
};
use core::fmt::Write as _;
use heapless::String;
use wavegraph_envelopes::adsr::TIMES_US;
use wavegraph_monosynth::{Adsr, Monosynth};
use wavegraph_polysynth::Polysynth;
use wavegraph_ui::{
    ColorPair, ColorScheme, Colorable, Point, Rect,
    embedded::rgb565,
    embedded_graphics::{
        prelude::{Drawable, Point as Pixel, Primitive},
        primitives::{Line, PrimitiveStyle},
    },
    lettering::{AsciiFont, GRID, HEADING, LEGEND},
    palette::rack,
};

const THEME: ColorScheme = Monosynth::COLOR_SCHEME;
pub(super) const RED: u32 = 0xFF6342;
pub(super) const ORANGE: u32 = 0xFFAB56;
pub(super) const POLY: ColorScheme = ColorScheme {
    face: 0x545150,
    surface: 0x333132,
    ink: 0xFFF9ED,
    muted: 0xD9D4CB,
    accent: ORANGE,
    selected: ColorPair::new(0xF3EDE1, DARK),
    ..Polysynth::<'_, VOICES>::COLOR_SCHEME
};
const AMBER: u32 = 0xFFB25D;
const SKY: u32 = 0x83CDF3;
const WHITE: u32 = rack::TEXT;
const DARK: u32 = 0x101616;
const SCOPE: u32 = THEME.scope.glass;
const PAGES: [Page; 3] = [Page::Tone, Page::Amp, Page::Filter];
const FADER_TOP: i32 = 202;
const FADER_BOTTOM: i32 = 252;
const TRAVEL: i32 = FADER_BOTTOM - FADER_TOP;

fn num(i: usize) -> i32 {
    i32::try_from(i).expect("panel coordinate")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hit {
    Select(u8),
    Page(Page),
    Fader(usize),
    Chord,
}

fn bounds(x: i32, y: i32, width: u32, height: u32) -> Rect {
    Rect {
        origin: Point::new(x, y),
        width,
        height,
    }
}

fn selector(page: Page) -> impl Iterator<Item = (Rect, u8, &'static str)> {
    let (start, spacing, labels): (_, _, &[&str]) = if page == Page::Filter {
        (226, 126, &["FOLLOW AMP", "INDEPENDENT"])
    } else {
        (144, 84, &["SINE", "TRI", "SAW", "SQR"])
    };
    labels.iter().enumerate().map(move |(i, &label)| {
        let x = start + num(i) * spacing;
        (
            bounds(x, 36, u32::try_from(spacing - 4).expect("key width"), 36),
            u8::try_from(i).expect("four choices"),
            label,
        )
    })
}

fn tab(i: usize) -> Rect {
    bounds(360, 76 + num(i) * 31, 116, 29)
}

fn chord_button() -> Rect {
    bounds(4, tab(0).origin.y, 112, tab(0).height)
}

fn fader_center(i: usize) -> i32 {
    120 * num(i) + 60
}

pub(crate) fn hit(x: i32, y: i32, page: Page, poly: bool) -> Option<Hit> {
    let point = Point::new(x, y);
    if poly && chord_button().contains(point) {
        return Some(Hit::Chord);
    }
    for (key, i, _) in selector(page) {
        if key.contains(point) {
            return Some(Hit::Select(i));
        }
    }
    for (i, target) in PAGES.into_iter().enumerate() {
        if tab(i).contains(point) {
            return Some(Hit::Page(target));
        }
    }
    // Include the cap at either end of its travel, but leave the printed
    // name and numeric readout outside the active area.
    if (FADER_TOP - 7..=FADER_BOTTOM + 7).contains(&y) {
        return (0..4)
            .find(|&i| x.abs_diff(fader_center(i)) < 30)
            .map(Hit::Fader);
    }
    None
}

/// Convert the captured cap's vertical position to the nearest detent.
/// The bottom of the rail is zero, and drags past either end stay pinned.
pub(crate) fn fader_at(y: i32, max: u8) -> u8 {
    let distance = FADER_BOTTOM - y.clamp(FADER_TOP, FADER_BOTTOM);
    u8::try_from((distance * i32::from(max) + TRAVEL / 2) / TRAVEL).expect("bounded by maximum")
}

impl Frame<'_> {
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, col: u32) {
        self.rect(
            x,
            y,
            u32::try_from(w).expect("width"),
            u32::try_from(h).expect("height"),
            rgb565(col),
        );
    }
    fn label(&mut self, x: i32, y: i32, s: &str, font: AsciiFont<'_>, bg: u32, fg: u32) {
        self.text(Pixel::new(x, y), s, font, 1, ink(rgb565(bg), rgb565(fg)));
    }
    fn center(&mut self, x: i32, y: i32, s: &str, font: AsciiFont<'_>, bg: u32, fg: u32) {
        self.label(x - num(font.width() * s.len()) / 2, y, s, font, bg, fg);
    }
    fn stroke(&mut self, x: i32, y: i32, x2: i32, y2: i32, color: u32) {
        let Ok(()) = Line::new(Pixel::new(x, y), Pixel::new(x2, y2))
            .into_styled(PrimitiveStyle::with_stroke(rgb565(color), 2))
            .draw(self);
    }
    fn icon(&mut self, x: i32, y: i32, icon: usize, c: u32) {
        let points: &[(i32, i32)] = match icon {
            0 => &[
                (0, 6),
                (3, 1),
                (5, 0),
                (7, 1),
                (13, 11),
                (15, 12),
                (17, 11),
                (20, 6),
            ],
            1 => &[(0, 12), (10, 0), (20, 12)],
            2 => &[(0, 12), (14, 0), (14, 12), (20, 7)],
            _ => &[
                (0, 12),
                (2, 12),
                (2, 0),
                (11, 0),
                (11, 12),
                (20, 12),
                (20, 0),
            ],
        };
        for pair in points.windows(2) {
            self.stroke(
                x + pair[0].0,
                y + pair[0].1,
                x + pair[1].0,
                y + pair[1].1,
                c,
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Harmony {
    pub(super) mode: &'static str,
    pub(super) notes: [Option<u8>; VOICES],
}

impl Harmony {
    fn draw(self, f: &mut Frame<'_>, previous: Option<Self>) {
        if previous.is_none_or(|v| self.mode != v.mode) {
            let area = chord_button();
            let Point { x, y } = area.origin;
            let paper = POLY.selected.fill;
            f.rect(x, y, area.width, area.height, rgb565(paper));
            f.fill(x, y, 50, 29, RED);
            f.center(x + 25, y + 9, "SHIFT+B", LEGEND, RED, DARK);
            f.center(x + 76, y + 8, self.mode, HEADING, paper, DARK);
            for i in 0..4 {
                f.fill(x + 101 + i, y + 13 + i, 7 - 2 * i, 1, DARK);
            }
        }
        for (i, pitch) in self.notes.into_iter().enumerate() {
            if previous.is_some_and(|v| v.notes[i] == pitch) {
                continue;
            }
            let x = 4 + num(i % 3) * 38;
            let y = tab(1 + i / 3).origin.y;
            let glass = 0x1E1C1C;
            f.fill(x, y, 36, 29, glass);
            let (lamp, glint, print) = if pitch.is_some() {
                (0xFF391B, 0xFF9B61, POLY.ink)
            } else {
                (0x502824, 0x713832, 0x988D84)
            };
            f.fill(x + 10, y + 4, 16, 5, lamp);
            f.fill(x + 10, y + 4, 16, 1, glint);
            let mut text = [0; 4];
            f.center(
                x + 18,
                y + 12,
                note_name(pitch, &mut text),
                HEADING,
                glass,
                print,
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct View {
    pub(super) page: Page,
    pub(super) patch: Patch,
    pub(super) velocity: Option<u8>,
    pub(super) poly: Option<Harmony>,
}

impl View {
    pub(super) fn draw(
        self,
        f: &mut Frame<'_>,
        previous: Option<Self>,
        trace: &Trace,
        new_sweep: bool,
    ) {
        let old =
            previous.filter(|v| v.page == self.page && v.poly.is_some() == self.poly.is_some());
        if old.is_none() {
            let theme = self.theme();
            let instrument = if self.poly.is_some() {
                Instrument::Poly
            } else {
                Instrument::Mono
            };
            f.fill(0, 32, 480, 250, theme.face);
            f.fill(0, 32, 480, 1, rack::EDGE);
            f.label(7, 46, instrument.name(), GRID, theme.face, theme.ink);
            self.tabs(f);
        }
        if let Some(poly) = self.poly {
            poly.draw(f, old.and_then(|v| v.poly));
        }
        if old.is_none_or(|v| v.selection() != self.selection()) {
            self.keys(f);
        }
        if old.is_none_or(|v| v.patch != self.patch) {
            for i in 0..4 {
                // Changing the waveform or switching PWM off can rename the
                // shape fader without moving it. Changing envelope source
                // also retints the entire bank, even for identical contours.
                if old.is_some_and(|v| {
                    v.patch.shared == self.patch.shared
                        && v.patch.label(v.page, i) == self.patch.label(self.page, i)
                        && v.patch.position(v.page, i) == self.patch.position(self.page, i)
                }) {
                    continue;
                }
                self.fader(f, i);
            }
        }

        let redraw = old.is_none_or(|v| match self.page {
            Page::Tone => new_sweep,
            _ => {
                self.patch.envelope(self.page) != v.patch.envelope(v.page)
                    || self.patch.shared != v.patch.shared
            }
        });
        if redraw {
            self.scope(f, trace);
        }
        if redraw || old.is_none_or(|v| v.velocity != self.velocity) {
            self.gate(f);
        }
    }

    fn theme(self) -> ColorScheme {
        if self.poly.is_some() { POLY } else { THEME }
    }

    fn selection(self) -> u8 {
        self.patch.selector(self.page).0
    }

    fn keys(self, f: &mut Frame<'_>) {
        let theme = self.theme();
        let (filter, oscillator) = self.tints();
        let tint = if self.page == Page::Filter {
            filter
        } else {
            oscillator
        };
        f.fill(121, 46, 16, 16, tint);
        f.label(126, 47, "B", HEADING, tint, DARK);
        if self.page == Page::Filter {
            f.label(146, 47, "VCF SOURCE", HEADING, theme.face, theme.muted);
        }
        for (area, i, label) in selector(self.page) {
            let Point { x, y } = area.origin;
            let (fill, txt) = if i == self.selection() {
                (tint, DARK)
            } else {
                (theme.surface, theme.ink)
            };
            f.rect(x, y, area.width, area.height, rgb565(fill));
            if self.page == Page::Filter {
                f.center(area.center().x, y + 11, label, HEADING, fill, txt);
            } else {
                f.icon(x + 10, y + 11, usize::from(i), txt);
                f.label(x + 41, y + 11, label, HEADING, fill, txt);
            }
        }
    }

    fn tabs(self, f: &mut Frame<'_>) {
        let theme = self.theme();
        for (i, page) in PAGES.into_iter().enumerate() {
            let area = tab(i);
            let Point { x, y } = area.origin;
            let (bg, col) = if self.page == page {
                (theme.selected.fill, DARK)
            } else {
                (theme.surface, theme.ink)
            };
            f.rect(x, y, area.width, area.height, rgb565(bg));
            if page == Page::Tone {
                for (k, h) in [4, 10, 6].into_iter().enumerate() {
                    let left = x + 11 + 7 * num(k);
                    f.fill(left, y + 8, 2, 13, col);
                    f.fill(left - 2, y + 7 + h, 6, 3, col);
                }
            } else {
                let sh = if page == Page::Amp { 5 } else { 10 };
                f.stroke(x + 9, y + 21, x + 14, y + 8, col);
                f.stroke(x + 14, y + 8, x + 20, y + 8 + sh, col);
                f.stroke(x + 20, y + 8 + sh, x + 26, y + 8 + sh, col);
                f.stroke(x + 26, y + 8 + sh, x + 31, y + 21, col);
            }
            f.label(
                x + 43,
                y + 8,
                ["TONE", "AMP ENV", "VCF ENV"][i],
                HEADING,
                bg,
                col,
            );
        }
    }

    fn scope(self, f: &mut Frame<'_>, trace: &Trace) {
        let left = if self.poly.is_some() { 120 } else { 4 };
        let width = 356 - left;
        f.fill(left, 76, width, 91, SCOPE);
        for x in (left + 16..356).step_by(32) {
            f.fill(x, 76, 1, 91, THEME.scope.grid);
        }
        for y in (88..166).step_by(18) {
            f.fill(left, y, width, 1, THEME.scope.grid);
        }
        f.fill(left, 124, width, 1, THEME.scope_center);
        if self.page == Page::Tone {
            // Leave one pixel at each edge for the two-pixel stroke. The
            // intervening intervals span one triggered sweep. A fixed
            // vertical scale keeps changes in amplifier gain visible.
            let point = |i: usize| {
                (
                    left + 1 + num(i) * (width - 3) / num(trace.len() - 1),
                    127 - i32::from(trace[i]) * 31 / 127,
                )
            };
            for i in 1..trace.len() {
                let (x, y) = point(i - 1);
                let (next_x, next_y) = point(i);
                f.stroke(x, y, next_x, next_y, THEME.scope.trace);
            }
        } else {
            envelope(f, self.patch.envelope(self.page), left, width);
        }
        let caption = match self.page {
            Page::Tone => "VCA OUT",
            Page::Amp => "AMP ENV",
            Page::Filter if self.patch.shared => "FOLLOWS AMP",
            Page::Filter => "VCF ENV",
        };
        f.fill(left + 3, 78, num(caption.len()) * 6 + 6, 13, SCOPE);
        f.label(left + 6, 79, caption, LEGEND, SCOPE, rack::LEVEL);
    }

    fn gate(self, f: &mut Frame<'_>) {
        let mut status = String::<13>::new();
        let (lamp, edge) = if let Some(v) = self.velocity {
            write!(status, "GATE  VEL {v:>3}").expect("three digits");
            (0xff4931, 0xff9c71)
        } else {
            status.push_str("GATE  VEL ---").expect("empty gate");
            (0x582927, 0x893E39)
        };
        f.fill(254, 78, 98, 13, SCOPE);
        f.fill(258, 82, 8, 5, lamp);
        f.fill(258, 82, 8, 1, edge);
        f.label(271, 79, &status, LEGEND, SCOPE, WHITE);
    }

    fn tints(self) -> (u32, u32) {
        if self.poly.is_some() {
            (RED, ORANGE)
        } else {
            (AMBER, SKY)
        }
    }

    fn fader(self, f: &mut Frame<'_>, i: usize) {
        let c = fader_center(i);
        let x = c - 60;
        let theme = self.theme();
        let (filter, oscillator) = self.tints();
        let pos = self.patch.position(self.page, i);
        let fg = match self.page {
            _ if pos.is_none() => theme.muted,
            Page::Tone if i < 2 => filter,
            Page::Tone => oscillator,
            Page::Filter if !self.patch.shared => filter,
            _ => theme.selected.fill,
        };
        f.fill(x + 2, 171, 116, 110, theme.surface);
        f.fill(x + 2, 171, 116, 2, fg);
        f.fill(x + 7, 177, 15, 15, fg);
        f.center(x + 15, 178, ["1", "2", "3", "4"][i], HEADING, fg, DARK);
        f.center(
            c + 10,
            178,
            self.patch.label(self.page, i),
            HEADING,
            theme.surface,
            theme.ink,
        );
        f.fill(c - 5, FADER_TOP - 5, 10, TRAVEL + 10, DARK);
        for t in 0..=10 {
            let w = if t % 5 == 0 { 14 } else { 8 };
            let col = if t % 5 == 0 {
                theme.muted
            } else if self.poly.is_some() {
                0x877E77
            } else {
                0x738782
            };
            let y = FADER_TOP + TRAVEL * t / 10;
            f.fill(c - 12 - w, y, w, 1, col);
            f.fill(c + 12, y, w, 1, col);
        }
        if let Some((value, max)) = pos {
            let range = i32::from(max);
            let y = FADER_BOTTOM - (TRAVEL * i32::from(value) + range / 2) / range;
            f.fill(c - 1, y, 2, FADER_BOTTOM + 1 - y, fg);
            f.fill(c - 19, y - 7, 38, 15, 0x0A1011);
            f.fill(c - 17, y - 5, 34, 11, 0x424C4C);
            f.fill(c - 17, y - 5, 34, 2, 0xB6C0BC);
            f.fill(c - 17, y - 1, 34, 3, fg);
            f.fill(c - 17, y + 4, 34, 2, 0x252B2B);
        }
        let value = self.patch.value(self.page, i);
        f.center(c, 262, &value, GRID, theme.surface, fg);
    }
}

/// Match the FM-1 envelope preview. The horizontal scale counts encoder
/// detents, giving even millisecond attacks room to show their slope. Every
/// timed segment gets seven more units, and the held key occupies twenty
/// units because its duration is up to the player. Inset the endpoints to
/// leave room for the stage markers on either scope.
fn envelope(f: &mut Frame<'_>, a: Adsr, left: i32, scope_width: i32) {
    let width = |us| 7 + num(TIMES_US.partition_point(|&t| t < us));
    let attack = width(a.attack_us);
    let decay = width(a.decay_us);
    let release = width(a.release_us);
    let total = attack + decay + 20 + release;
    let mark = |unit| left + 12 + (scope_width - 26) * unit / total;
    let start = mark(0);
    let peak = mark(attack);
    let hold = mark(attack + decay);
    let off = mark(attack + decay + 20);
    let end = mark(total);
    // Attack is linear. The squared remaining fraction on decay and
    // release matches the envelope law. Plot 61 pixels of height above
    // the baseline at row 159, with the plateau at the sustain percentage.
    let sus = 61 * i32::from(a.sustain_percent) / 100;
    let y = |x: i32| {
        159 - if x < peak {
            61 * (x - start) / (peak - start)
        } else if x < hold {
            sus + (61 - sus) * (hold - x).pow(2) / (hold - peak).pow(2)
        } else if x < off {
            sus
        } else {
            sus * (end - x).pow(2) / (end - off).pow(2)
        }
    };
    for x in start..end {
        f.fill(
            x,
            y(x),
            1,
            159 - y(x),
            if (x - left) % 32 == 16 {
                0x154331
            } else {
                0x0A3022
            },
        );
    }
    for x in [peak, hold, off] {
        for py in (96..159).step_by(4) {
            f.fill(x, py, 1, 2, 0x428960);
        }
    }
    for x in start..end {
        f.stroke(x, y(x), x + 1, y(x + 1), THEME.scope.trace);
    }
    for x in [start, peak, hold, off, end] {
        f.fill(x - 2, y(x) - 2, 5, 5, THEME.scope_peak);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{panel::PIXELS, scope::FLAT};
    use wavegraph_ui::embedded_graphics::pixelcolor::IntoStorage;

    #[test]
    fn only_visible_controls_accept_touch_and_drags_clamp_at_the_caps() {
        let hit = |x, y, page| hit(x, y, page, false);
        assert_eq!(hit(144, 36, Page::Tone), Some(Hit::Select(0)));
        assert_eq!(hit(224, 36, Page::Tone), None);
        assert_eq!(hit(475, 71, Page::Amp), Some(Hit::Select(3)));
        assert_eq!(hit(144, 36, Page::Filter), None);
        assert_eq!(hit(226, 36, Page::Filter), Some(Hit::Select(0)));
        assert_eq!(hit(473, 71, Page::Filter), Some(Hit::Select(1)));
        assert_eq!(hit(474, 71, Page::Filter), None);
        for (i, page) in PAGES.into_iter().enumerate() {
            let p = tab(i).center();
            assert_eq!(hit(p.x, p.y, Page::Tone), Some(Hit::Page(page)));
        }
        for i in 0..4 {
            let x = fader_center(i);
            assert_eq!(hit(x, 194, Page::Tone), None);
            assert_eq!(hit(x, 195, Page::Tone), Some(Hit::Fader(i)));
            assert_eq!(hit(x, 259, Page::Tone), Some(Hit::Fader(i)));
            assert_eq!(hit(x, 260, Page::Tone), None);
        }
        assert_eq!(fader_at(i32::MIN, 100), 100);
        assert_eq!(fader_at(227, 66), 33);
        assert_eq!(fader_at(i32::MAX, 100), 0);
    }

    #[test]
    fn only_poly_has_a_chord_switch_and_the_lamps_are_read_only() {
        for page in PAGES {
            for (x, y) in [(4, 76), (45, 90), (115, 104)] {
                assert_eq!(hit(x, y, page, true), Some(Hit::Chord));
                assert_eq!(hit(x, y, page, false), None);
            }
            for (x, y) in [
                (3, 90),
                (116, 90),
                (45, 75),
                (45, 105),
                (45, 124),
                (45, 150),
            ] {
                assert_eq!(hit(x, y, page, true), None);
            }
        }
    }

    #[test]
    fn retained_pixels_match_a_fresh_draw_across_all_three_pages() {
        let mut retained = [0; PIXELS];
        let mut fresh = [0; PIXELS];
        let mut previous = None;
        let mut previous_trace = FLAT;
        let sweep = core::array::from_fn(|i| if i % 2 == 0 { 127 } else { -127 });
        let mut v = View {
            page: Page::Tone,
            patch: Patch::initial(),
            velocity: None,
            poly: None,
        };
        let mut compare = |v: View, trace: &Trace| {
            v.draw(
                &mut Frame(&mut retained),
                previous,
                trace,
                previous_trace != *trace,
            );
            fresh.fill(0);
            v.draw(&mut Frame(&mut fresh), None, trace, true);
            assert!(fresh == retained, "retained pixels differ on {:?}", v.page);
            let lit = retained[83 * 480 + 258] == rgb565(0xff4931).into_storage();
            assert_eq!(lit, v.velocity.is_some());
            if let Some(poly) = v.poly {
                for (i, pitch) in poly.notes.iter().enumerate() {
                    let lamp = (114 + i / 3 * 31) * 480 + 16 + 38 * (i % 3);
                    let lit = retained[lamp] == rgb565(0xFF391B).into_storage();
                    assert_eq!(lit, pitch.is_some(), "voice {i}");
                }
            }
            previous = Some(v);
            previous_trace = *trace;
        };
        compare(v, &FLAT);
        compare(v, &sweep);
        v.velocity = Some(104);
        compare(v, &sweep);
        v.patch.select(Page::Tone, 2);
        compare(v, &FLAT);
        v.patch.select(Page::Tone, 3);
        v.patch.set(Page::Tone, 3, 0);
        compare(v, &FLAT);
        v.patch.set(Page::Tone, 3, 10);
        compare(v, &FLAT);
        v.page = Page::Amp;
        compare(v, &sweep);
        v.velocity = None;
        compare(v, &FLAT);
        v.page = Page::Filter;
        v.patch.select(Page::Filter, 0);
        compare(v, &FLAT);
        v.patch.select(Page::Filter, 1);
        compare(v, &FLAT);
        v.patch.set(Page::Filter, 2, 100);
        v.patch.set(Page::Filter, 3, 36);
        compare(v, &FLAT);
        v.page = Page::Tone;
        compare(v, &sweep);
        v.patch = Patch::poly();
        v.poly = Some(Harmony {
            mode: "POLY",
            notes: [None; VOICES],
        });
        compare(v, &sweep);
        v.velocity = Some(103);
        v.poly = Some(Harmony {
            mode: "POLY",
            notes: [1, 60, 63, 67, 70, 127].map(Some),
        });
        compare(v, &sweep);
        v.poly.as_mut().expect("poly view").notes[1] = None;
        compare(v, &FLAT);
        v.poly.as_mut().expect("poly view").mode = "MIN11";
        compare(v, &FLAT);
        v.page = Page::Amp;
        compare(v, &sweep);
        v.page = Page::Filter;
        compare(v, &sweep);
        v.patch.select(Page::Filter, 0);
        compare(v, &FLAT);
        v.velocity = None;
        v.poly.as_mut().expect("poly view").notes = [None; VOICES];
        compare(v, &FLAT);
    }
}
