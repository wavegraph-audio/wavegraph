//! VIBE framebuffer, instrument views, transport strip, and softkeys.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Panel coordinates, fixed font sizes, byte colors and 128 scope samples fit the intermediate integer types"
)]

mod bass;
pub(crate) mod drums;
pub(crate) mod guitar;
pub(crate) mod hoover;
pub(crate) mod mixer;
pub(crate) mod performance;
mod picker;
pub(crate) mod supersaw;
pub(crate) mod synth;

pub(crate) use picker::hit as picker_hit;

use crate::{
    controls::{Controls, Page},
    instrument::Instrument,
    link::Meters,
    scope::{FLAT, Trace},
};
use core::convert::Infallible;
use core::fmt::Write as _;
use heapless::String;
use wavegraph_303::{FactoryPreset, Tb303};
use wavegraph_core::Preset as _;
use wavegraph_ui::{
    ColorScheme, Colorable,
    embedded::rgb565,
    embedded_graphics::{
        pixelcolor::{IntoStorage, Rgb565},
        prelude::*,
        primitives::{Line, PrimitiveStyle, Rectangle},
    },
    lettering::{AsciiFont, BADGES, HEADING, LEGEND, Mask},
    palette::rack,
};

pub(crate) const PIXELS: usize = 480 * 320;
const SCREEN: Size = Size::new(480, 320);
// Keep the font notice with the standalone Wasm that users drop onto the Playground.
#[cfg(target_arch = "wasm32")]
#[used]
#[unsafe(link_section = "wavegraph.font-license")]
static FONT_NOTICE: [u8; wavegraph_ui::lettering::FONT_LICENSE.len()] =
    *wavegraph_ui::lettering::FONT_LICENSE
        .as_bytes()
        .first_chunk()
        .expect("the notice length is known");

/// Row-major RGB565 in WASM memory, shared directly with the VIBE host.
pub(crate) struct Frame<'a>(&'a mut [u16; PIXELS]);

impl OriginDimensions for Frame<'_> {
    fn size(&self) -> Size {
        SCREEN
    }
}

impl DrawTarget for Frame<'_> {
    type Color = Rgb565;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        let (rows, _) = self.0.as_chunks_mut::<480>();
        for Pixel(point, color) in pixels {
            if let (Ok(x @ 0..480), Ok(y @ 0..320)) =
                (usize::try_from(point.x), usize::try_from(point.y))
            {
                rows[y][x] = color.into_storage();
            }
        }
        Ok(())
    }

    fn fill_solid(&mut self, area: &Rectangle, color: Rgb565) -> Result<(), Self::Error> {
        let clip = |range: core::ops::Range<i32>, limit: usize| {
            let bound = |point| usize::try_from(point).unwrap_or(0).min(limit);
            bound(range.start)..bound(range.end)
        };
        let columns = clip(area.columns(), 480);
        let (rows, _) = self.0.as_chunks_mut::<480>();
        let visible = clip(area.rows(), rows.len());
        for row in &mut rows[visible] {
            row[columns.clone()].fill(color.into_storage());
        }
        Ok(())
    }
}

impl Frame<'_> {
    pub(crate) fn rect(&mut self, x: i32, y: i32, width: u32, height: u32, color: Rgb565) {
        let area = Rectangle::new(Point::new(x, y), Size::new(width, height));
        let Ok(()) = self.fill_solid(&area, color);
    }

    pub(crate) fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, col: u32) {
        self.rect(
            x,
            y,
            u32::try_from(w).expect("width"),
            u32::try_from(h).expect("height"),
            rgb565(col),
        );
    }
    pub(crate) fn label(&mut self, x: i32, y: i32, s: &str, font: AsciiFont<'_>, bg: u32, fg: u32) {
        self.text(Point::new(x, y), s, font, 1, ink(rgb565(bg), rgb565(fg)));
    }
    pub(crate) fn center(
        &mut self,
        x: i32,
        y: i32,
        s: &str,
        font: AsciiFont<'_>,
        bg: u32,
        fg: u32,
    ) {
        self.label(
            x - i32::try_from(font.width() * s.len()).expect("panel text width") / 2,
            y,
            s,
            font,
            bg,
            fg,
        );
    }

    fn mask(&mut self, at: Point, mask: Mask<'_>, scale: u8, colors: [Rgb565; 4]) {
        mask.draw_scaled(
            wavegraph_ui::Point::new(at.x, at.y),
            scale,
            |r, coverage| {
                self.rect(
                    r.origin.x,
                    r.origin.y,
                    r.width,
                    r.height,
                    colors[usize::from(coverage)],
                );
            },
        );
    }

    pub(crate) fn text(
        &mut self,
        at: Point,
        text: &str,
        font: AsciiFont<'_>,
        scale: u8,
        colors: [Rgb565; 4],
    ) {
        let mut pen = at;
        let advance = i32::try_from(font.width()).expect("panel glyph width") * i32::from(scale);
        for byte in text.bytes() {
            self.mask(pen, font.glyph(byte), scale, colors);
            pen.x += advance;
        }
    }
}

// Four coverage levels in the FM-1 panel masks, interpolated in RGB565.
pub(crate) fn ink(paper: Rgb565, color: Rgb565) -> [Rgb565; 4] {
    let mix = |a: u8| {
        let channel = |bg, fg| ((3 - a) * bg + a * fg + 1) / 3;
        Rgb565::new(
            channel(paper.r(), color.r()),
            channel(paper.g(), color.g()),
            channel(paper.b(), color.b()),
        )
    };
    [paper, mix(1), mix(2), color]
}

// A note name and octave fit in four ASCII bytes, including the MIDI octave -1.
pub(crate) fn note_name(note: Option<u8>, buffer: &mut [u8; 4]) -> &str {
    let Some(note @ 0..=127) = note else {
        return "---";
    };
    let name = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ][usize::from(note % 12)];
    buffer[..name.len()].copy_from_slice(name.as_bytes());
    let len = if note < 12 {
        buffer[name.len()..name.len() + 2].copy_from_slice(b"-1");
        name.len() + 2
    } else {
        buffer[name.len()] = b'0' + note / 12 - 1;
        name.len() + 1
    };
    core::str::from_utf8(&buffer[..len]).expect("ASCII note")
}

const HEADER_TABS: i32 = 36;

pub(crate) fn header_hit(x: i32, y: i32) -> Option<usize> {
    if (0..32).contains(&y) && (0..4 * HEADER_TABS).contains(&x) {
        usize::try_from(x / HEADER_TABS).ok()
    } else {
        None
    }
}

pub(crate) fn scheme(instrument: Instrument) -> ColorScheme {
    match instrument {
        Instrument::Tb303 => Tb303::COLOR_SCHEME,
        Instrument::Tr808 => wavegraph_808::Tr808::COLOR_SCHEME,
        Instrument::Tr909 => wavegraph_909::Tr909::COLOR_SCHEME,
        Instrument::Mono => wavegraph_monosynth::Monosynth::COLOR_SCHEME,
        Instrument::Poly => synth::POLY,
        Instrument::Hoover => wavegraph_hoover::Hoover::COLOR_SCHEME,
        Instrument::Guitar => wavegraph_guitar::Guitar::COLOR_SCHEME,
        Instrument::Supersaw => supersaw::THEME,
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Header {
    channel: usize,
    instrument: Instrument,
    can_swap: bool,
    title: &'static str,
    slot: u8,
    bpm: u16,
    playing: bool,
    note: Option<u8>,
}

impl Header {
    fn draw(self, frame: &mut Frame<'_>) {
        let back = rgb565(rack::BACK);
        let print = rgb565(rack::TEXT);
        frame.rect(0, 0, 480, 32, back);
        for (ch, label) in ["1", "2", "3", "4"].into_iter().enumerate() {
            let x = i32::try_from(ch).expect("four tabs") * HEADER_TABS;
            let bg = rgb565(if ch == self.channel {
                rack::LEVEL
            } else {
                rack::PLATE
            });
            let fg = if ch == self.channel {
                rgb565(rack::INK)
            } else {
                print
            };
            frame.rect(x, 0, 35, 31, bg);
            frame.text(
                Point::new(x + 11, 7),
                label,
                wavegraph_ui::lettering::GRID,
                1,
                ink(bg, fg),
            );
            // The active tab can be tapped again to open its instrument list.
            if ch == self.channel && self.can_swap {
                frame.rect(x + 25, 14, 7, 1, fg);
                frame.rect(x + 26, 15, 5, 1, fg);
                frame.rect(x + 27, 16, 3, 1, fg);
                frame.rect(x + 28, 17, 1, 1, fg);
            }
        }
        let secondary = ink(back, rgb565(rack::MUTED));
        if self.instrument.is_synth() || self.instrument == Instrument::Supersaw {
            frame.text(Point::new(153, 2), "WAVEFORM", LEGEND, 1, secondary);
        } else {
            frame.text(
                Point::new(153, 2),
                self.instrument.name(),
                LEGEND,
                1,
                secondary,
            );
            let kind = if self.instrument.is_melodic() {
                "PRESET"
            } else {
                "VOICE"
            };
            frame.text(Point::new(196, 2), kind, LEGEND, 1, secondary);
        }
        frame.text(
            Point::new(153, 14),
            self.title,
            HEADING,
            1,
            ink(back, print),
        );
        frame.text(Point::new(257, 2), "PATTERN", LEGEND, 1, secondary);
        let mut slot = String::<3>::new();
        write!(slot, "{:02}", self.slot + 1).expect("factory pattern slot");
        frame.text(Point::new(257, 14), &slot, HEADING, 1, ink(back, print));
        if let Some(n) = self.note {
            let mut buf = [0; 4];
            frame.text(
                Point::new(305, 10),
                note_name(Some(n), &mut buf),
                LEGEND,
                1,
                ink(back, rgb565(rack::LIVE)),
            );
        }
        let mut tempo = String::<8>::new();
        write!(tempo, "{} BPM", self.bpm).expect("bounded tempo");
        frame.text(Point::new(350, 9), &tempo, HEADING, 1, ink(back, print));
        frame.text(
            Point::new(423, 9),
            if self.playing { "PLAY" } else { "STOP" },
            HEADING,
            1,
            ink(
                back,
                rgb565(if self.playing {
                    rack::LIVE
                } else {
                    rack::MUTED
                }),
            ),
        );
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Footer {
    page: Page,
    picker: bool,
    muted: bool,
    note_source: Option<wavegraph_sequencer::track::TrackId>,
    labels: [&'static core::ffi::CStr; 6],
}

impl Footer {
    fn draw(self, frame: &mut Frame<'_>) {
        let back = rgb565(rack::BACK);
        frame.rect(0, 282, 480, 38, back);
        let mut labels = self
            .labels
            .map(|label| label.to_str().expect("ASCII softkey"));
        let lit = if self.picker {
            frame.center(
                280,
                295,
                "TURN A TO BROWSE   TAP TO LOAD",
                HEADING,
                rack::BACK,
                rack::TEXT,
            );
            [false, false, false, false, false, true]
        } else {
            labels[0] = match self.note_source.map(|id| id.number()) {
                Some(1) => "OUT 1",
                Some(2) => "OUT 2",
                Some(3) => "OUT 3",
                Some(4) => "OUT 4",
                _ => "OUT OFF",
            };
            [
                self.note_source.is_some(),
                self.page == Page::Sound,
                matches!(self.page, Page::Mix | Page::Perform(_)) || labels[2].starts_with("SOLO"),
                self.muted,
                false,
                self.page == Page::Seq,
            ]
        };
        for (i, (label, on)) in labels.into_iter().zip(lit).enumerate() {
            if label.is_empty() {
                continue;
            }
            let x = i32::try_from(i).expect("six softkeys") * 80;
            let bg = rgb565(if on && i == 3 {
                rack::PEAK
            } else if on {
                rack::LEVEL
            } else {
                rack::PLATE
            });
            let fg = rgb565(if on { rack::INK } else { rack::TEXT });
            frame.rect(x + 2, 285, 76, 32, bg);
            frame.text(
                Point::new(x + 7, 288),
                ["F1", "F2", "F3", "F4", "F5", "F6"][i],
                LEGEND,
                1,
                ink(bg, fg),
            );
            frame.text(Point::new(x + 22, 298), label, HEADING, 1, ink(bg, fg));
        }
    }
}

fn scope(frame: &mut Frame<'_>, trace: &Trace) {
    let theme = Tb303::COLOR_SCHEME.to_rgb565();
    let glass = theme.scope.glass;
    frame.rect(249, 179, 218, 90, glass);
    for x in (262..466).step_by(24) {
        frame.rect(x, 179, 1, 90, theme.scope.grid);
    }
    for y in [200, 248] {
        frame.rect(249, y, 218, 1, theme.scope.grid);
    }
    frame.rect(249, 224, 218, 1, theme.scope_center);
    let step = i32::try_from(trace.len() - 1).expect("scope points");
    let point = |i: usize| {
        Point::new(
            249 + i32::try_from(i).expect("scope point") * 217 / step,
            224 - i32::from(trace[i]) * 42 / 127,
        )
    };
    let style = PrimitiveStyle::with_stroke(theme.scope.trace, 1);
    for i in 1..trace.len() {
        let Ok(()) = Line::new(point(i - 1), point(i))
            .into_styled(style)
            .draw(frame);
    }
    frame.rect(253, 182, 51, 11, glass);
    frame.text(
        Point::new(255, 182),
        "OUT/ENV",
        LEGEND,
        1,
        ink(glass, theme.scope.trace),
    );
}

fn help(frame: &mut Frame<'_>, page: Page, instrument: Instrument) {
    let sequencer = page == Page::Seq;
    let bg = rgb565(rack::PLATE);
    frame.rect(0, 32, 480, 250, bg);
    let guide = if matches!(page, Page::Perform(_) | Page::Mix | Page::Contours) {
        [
            ("K2", "Envelope. Tap 303 traces to return"),
            ("K3", "Arp. Press again to latch the chord"),
            ("K4", "Open the strip sends and pan"),
            ("B / TABS", "Select a bank. Gold edits the master"),
            ("F5 / ON", "Enable or bypass the displayed bank"),
            ("1-4", "Turn or drag the four faders"),
            ("SOLO", "Isolate this strip. Mutes stay put"),
            ("RESET", "Restore only the displayed bank"),
            ("SEND", "Room and echo follow channel level"),
            ("STOP", "Clear latched notes and return tails"),
        ]
    } else if sequencer && instrument.is_polyphonic() {
        [
            ("F6", "Switch between the grid and note editor"),
            ("PADS / TAP", "Toggle step. SHIFT or NOTES only selects"),
            ("1 / 2", "Move step, select bar or note in NOTES"),
            ("B / 3", "Pitch and velocity of the selected note"),
            ("NOTES", "Play keys to add. Drag note for velocity"),
            ("SHIFT + KEY", "Remove that pitch in NOTES"),
            ("SHIFT + 1-3", "Rotate lane, set gate, set loop length"),
            ("F5 TOOLS", "1 selects. DATA applies. K4 undoes"),
            ("REC", "Record chords. SHIFT + REC saves stopped"),
            ("HOME", "Return to the sequencer"),
        ]
    } else if sequencer {
        [
            ("PADS / TAP", "Toggle step. Hold + turn 3 for velocity"),
            ("1 / 2 / B", "Step, bar, and pitch or drum voice"),
            ("3 / 4", "Velocity and tempo. SHIFT + 4 shuffle"),
            ("SHIFT + 1-3", "Rotate lane, set gate, set loop length"),
            ("F5 TOOLS", "1 selects. DATA applies. K4 undoes"),
            ("MARK", "Move to extend. Tap MARK to deselect"),
            ("REC", "Keys write steps. During play, overdub"),
            ("SHIFT + REC", "Save patterns while stopped"),
            ("SHIFT + A", "Swap instrument. Release SHIFT to load"),
            ("HOME", "Return to the sequencer"),
        ]
    } else if instrument == Instrument::Supersaw {
        [
            ("A / SHIFT + A", "Choose channel or change instrument"),
            ("B / PRESET", "Super Saw, Wide Pad, or Pluck"),
            ("F5 / PAGE", "Tone, amplifier, or filter envelope"),
            ("1 DETUNE", "Spread six saws around the center"),
            ("2 MIX", "Raise or lower the six side saws"),
            ("3 / 4", "Low-pass cutoff and resonance"),
            ("ENV", "Attack, decay, sustain, and release"),
            ("POLY 6", "Each lit bar shows one held pitch"),
            ("F6 / SEQ", "Record or edit six notes per step"),
            ("F1 / OUT", "Send a single note to MIDI and CV/gate"),
        ]
    } else if instrument == Instrument::Guitar {
        [
            ("A / SHIFT + A", "Select channel or change instrument"),
            ("B / PRESET", "Turn B or tap to cycle 9PM, NYLON, HOOKY"),
            ("F5 / PAGE", "Switch between waveform and bend curve"),
            ("WAVE", "Depth, start delay, rise and return"),
            ("BEND", "Delay, rise, hold and return in ms"),
            ("DEPTH", "Set a bend from -12 to +12 semitones"),
            ("PICKUP", "Each lit pole shows one held key"),
            ("1 TO 4", "Turn or drag a knob. Pick again to hear"),
            ("F6 / SEQ", "Record or edit six notes per step"),
            ("F1 / OUT", "Send a single note to MIDI and CV/gate"),
        ]
    } else if instrument == Instrument::Hoover {
        [
            ("A / SHIFT + A", "Select channel or change instrument"),
            ("B / SOUND", "Recall a patch or tap its number"),
            ("F5 / PAGE", "Cycle banks or tap one above the sliders"),
            ("MAIN", "Cutoff, pitch sweep, PWM, chorus rate"),
            ("ENV TIME", "T1 to T3 shape the sweep. T4 is release"),
            ("ENV LEVEL", "L1 to L3 set targets. 4 sets resonance"),
            ("DCO", "Pulse, saw, sub wave, and sub level"),
            ("MOD", "High pass, VCF envelope, PWM rate, noise"),
            ("F6 / SEQ", "Record or edit six notes per step"),
            ("F1 / OUT", "Send the root only to MIDI and CV/gate"),
        ]
    } else if instrument.is_synth() {
        let poly = instrument == Instrument::Poly;
        [
            ("A / CHANNEL", "Select channel. Tap active tab to swap"),
            ("SHIFT + A", "Swap instrument. Release SHIFT to load"),
            ("B / SOUND", "Select wave or change VCF ENV source"),
            ("F5 / PAGE", "Tone, amp envelope, filter envelope"),
            ("TONE 1-4", "Cutoff, VCF depth, shape, PWM rate"),
            if poly {
                ("SHIFT + B", "Select POLY or a one-key chord")
            } else {
                ("SQUARE", "Raise PWM rate to sweep pulse width")
            },
            ("ENV 1-4", "Attack, decay, sustain, release"),
            ("FOLLOW AMP", "Both envelopes use the amp controls"),
            if poly {
                ("F6 / SEQ", "Record or edit up to six notes per step")
            } else {
                ("F6 / SEQ", "Edit patterns. DATA selects a pattern")
            },
            if poly {
                ("F1 / OUT", "Send the root only to MIDI and CV/gate")
            } else {
                ("F1 / OUT", "Route this synth to MIDI and CV/gate")
            },
        ]
    } else {
        [
            ("A / CHANNEL", "Select channel. Tap active tab to swap"),
            ("K2 / K3 / K4", "Envelope, arpeggio, or strip effects"),
            ("SHIFT + A", "Swap instrument. Release SHIFT to load"),
            ("B / SOUND", "303 preset or drum voice. SHIFT+B for gain"),
            ("DATA / PATTERN", "Choose a pattern on the current channel"),
            ("1-4 / SOUND", "Edit dials. F5 selects the 303 bank"),
            ("1-4 / MIX", "Set levels. Tap a channel's mute switch"),
            ("F6 / SEQ", "Edit patterns. HOME there for help"),
            ("PLAY / STOP", "Start or stop the four patterns"),
            ("F1 / OUT", "Route this bass to MIDI and CV/gate"),
        ]
    };
    for (row, (key, action)) in guide.into_iter().enumerate() {
        let y = 42 + i32::try_from(row).expect("ten help rows") * 24;
        frame.text(
            Point::new(10, y),
            key,
            HEADING,
            1,
            ink(bg, rgb565(rack::LEVEL)),
        );
        frame.text(
            Point::new(127, y),
            action,
            HEADING,
            1,
            ink(bg, rgb565(rack::TEXT)),
        );
    }
}

fn badge(frame: &mut Frame<'_>, channel: usize, instrument: Instrument) {
    let theme = scheme(instrument).to_rgb565();
    let bg = theme.selected.fill;
    frame.rect(3, 35, 60, 72, theme.ink);
    frame.rect(5, 37, 56, 68, bg);
    frame.mask(
        Point::new(9, 39),
        BADGES.frame(channel).expect("four channel digits"),
        2,
        ink(bg, theme.selected.ink),
    );
}

/// The frame only needs its current panel, the two common strips, and the
/// waveform already on glass to decide which regions to restore on a draw.
#[derive(Clone, Copy, PartialEq)]
enum Body {
    Picker(picker::View),
    Bass(bass::View),
    Synth(synth::View),
    Hoover(hoover::View),
    Guitar(guitar::View),
    Supersaw(supersaw::View),
    Drums(drums::DrumPanel),
    Mixer(mixer::View),
    Perform(performance::View),
    Contours(wavegraph_303::Program),
    Sequence {
        revision: u32,
        head: Option<u8>,
        queued: bool,
    },
    Help,
}

pub(crate) struct Display {
    header: Option<Header>,
    footer: Option<Footer>,
    body: Option<Body>,
    trace: Trace,
    badge: bool,
}

impl Display {
    pub(crate) const fn new() -> Self {
        Self {
            header: None,
            footer: None,
            body: None,
            trace: FLAT,
            badge: false,
        }
    }

    pub(crate) fn draw(
        &mut self,
        pixels: &mut [u16; PIXELS],
        controls: &mut Controls,
        meters: &Meters,
        trace: &Trace,
        automation: [[u8; 10]; 4],
    ) {
        let ch = controls.channel;
        let state = &controls.settings;
        let instrument = controls.instrument(ch);
        let model = instrument.model(ch);
        let uses_gate = instrument.is_polyphonic()
            || instrument == Instrument::Mono
            || (instrument == Instrument::Tb303 && state.performance.arp(ch).is_some());
        let gate = if uses_gate {
            meters.gate(ch, controls.patterns.assignments()[ch])
        } else {
            None
        };
        let header = Header {
            channel: ch,
            instrument,
            can_swap: controls.page != Page::Help && controls.picker.is_none(),
            title: if instrument.is_synth() {
                controls.synth_patch(ch).wave_name()
            } else if instrument == Instrument::Supersaw {
                crate::supersaw::Patch::PRESETS[usize::from(controls.saw_preset[ch])].0
            } else if instrument == Instrument::Hoover {
                wavegraph_hoover::Patch::PRESETS[usize::from(controls.hoover_preset[ch])].0
            } else if instrument == Instrument::Guitar {
                wavegraph_guitar::PRESETS[usize::from(controls.guitar_preset[ch])].name()
            } else if instrument == Instrument::Tb303 {
                FactoryPreset::ALL[usize::from(state.bass[ch].preset)].name()
            } else if controls.page == Page::Seq {
                drums::voice_label(model, controls.patterns.voice(ch))
            } else {
                drums::voice_label(model, state.kits[ch].voice)
            },
            bpm: state.transport.bpm,
            slot: controls.patterns.slot(ch),
            playing: state.transport.playing(),
            note: if uses_gate {
                gate.map(|note| note.number)
            } else {
                controls.live_note().map(|n| n.0)
            },
        };
        let footer = Footer {
            page: controls.page,
            picker: controls.picker.is_some(),
            muted: state.muted[ch],
            note_source: state.note_route.source(),
            labels: controls.labels(),
        };
        let overlay = controls.overlay > 0 && !footer.picker;
        controls.overlay = controls.overlay.saturating_sub(1);
        let mut frame = Frame(pixels);
        // After our callback, SDK 29 draws its SHIFT+DATA focus outline over
        // a softkey and its caption over the bottom of the instrument. Both
        // occupy our retained framebuffer. The affected softkey always covers
        // its otherwise plain top margin, even when focus moves or closes.
        let host_focus =
            (0..6).any(|i| frame.0[282 * 480 + i * 80 + 1] != rgb565(rack::BACK).into_storage());
        let old = self.body.filter(|_| {
            self.header
                .is_some_and(|h| h.channel == ch && h.instrument == instrument)
                && (!self.badge || overlay)
                && !host_focus
        });
        let peaks = meters.take_peaks();
        let body = if let Some(picker) = controls.picker {
            Body::Picker(picker::View {
                channel: ch,
                assigned: instrument,
                choice: picker.choice,
                held: picker.held,
            })
        } else {
            match controls.page {
                Page::Sound if instrument.is_synth() => Body::Synth(synth::View {
                    patch: controls.synth_patch(ch),
                    page: controls.synth_page[ch],
                    velocity: gate.map(|note| note.velocity),
                    poly: (instrument == Instrument::Poly).then(|| synth::Harmony {
                        mode: state.chord[ch].label(),
                        notes: meters.poly_notes(ch, controls.patterns.assignments()[ch]),
                    }),
                }),
                Page::Sound if instrument == Instrument::Hoover => Body::Hoover(hoover::View {
                    patch: state.hoover[ch],
                    page: controls.hoover_page[ch],
                    preset: controls.hoover_preset[ch],
                    notes: meters.poly_notes(ch, controls.patterns.assignments()[ch]),
                }),
                Page::Sound if instrument == Instrument::Supersaw => {
                    Body::Supersaw(supersaw::View {
                        patch: state.supersaw[ch],
                        page: controls.saw_page[ch],
                        notes: meters.poly_notes(ch, controls.patterns.assignments()[ch]),
                    })
                }
                Page::Sound if instrument == Instrument::Guitar => Body::Guitar(guitar::View {
                    params: state.guitar[ch],
                    page: controls.guitar_page[ch],
                    preset: controls.guitar_preset[ch],
                    notes: meters.poly_notes(ch, controls.patterns.assignments()[ch]),
                }),
                Page::Sound if instrument == Instrument::Tb303 => Body::Bass(bass::View {
                    program: state.bass[ch].program,
                    automation: automation[ch],
                    bank: controls.row[ch],
                }),
                Page::Sound => {
                    let mut kit = state.kits[ch];
                    kit.active = meters.active(ch, controls.patterns.assignments()[ch]);
                    Body::Drums(kit)
                }
                Page::Perform(bank) => Body::Perform(performance::View {
                    bank,
                    channel: ch,
                    melodic: instrument.is_melodic(),
                    guitar: instrument == Instrument::Guitar,
                    patch: state.performance,
                }),
                Page::Contours => {
                    let mut program = state.bass[ch].program;
                    for p in wavegraph_303::Parameter::ALL {
                        let value = automation[ch][p as usize];
                        if value <= 127 {
                            program.set(p.message(value));
                        }
                    }
                    Body::Contours(program)
                }
                Page::Mix => Body::Mixer(mixer::View {
                    assignments: core::array::from_fn(|index| controls.instrument(index)),
                    levels: state.levels,
                    muted: state.muted,
                    peaks,
                    channel: ch,
                }),
                Page::Seq => {
                    let position =
                        meters.position(ch, state.transport, controls.patterns.assignments()[ch]);
                    let wanted = controls.patterns.slot(ch);
                    let head = position.and_then(|(slot, step)| (slot == wanted).then_some(step));
                    Body::Sequence {
                        revision: controls.edit_revision,
                        head,
                        queued: position.is_some_and(|(slot, _)| slot != wanted),
                    }
                }
                Page::Help => Body::Help,
            }
        };
        if self.header != Some(header) {
            header.draw(&mut frame);
        }
        if self.footer != Some(footer) || host_focus {
            footer.draw(&mut frame);
        }
        // The synth scope overlaps the temporary channel badge. Reapply
        // the badge even when the only change underneath is a new sweep.
        let new_sweep = self.trace != *trace
            && match body {
                Body::Synth(v) => v.page == crate::synth::Page::Tone,
                Body::Supersaw(v) => v.page == crate::synth::Page::Tone,
                Body::Hoover(v) => v.shows_scope(),
                Body::Guitar(v) => v.page == crate::guitar::Page::Wave,
                _ => false,
            };
        let changed = old != Some(body) || new_sweep;
        if changed {
            match body {
                Body::Picker(view) => view.draw(
                    &mut frame,
                    if let Some(Body::Picker(previous)) = old {
                        Some(previous)
                    } else {
                        None
                    },
                ),
                Body::Bass(view) => bass::draw(
                    &mut frame,
                    &view,
                    if let Some(Body::Bass(ref v)) = old {
                        Some(v)
                    } else {
                        None
                    },
                ),
                Body::Synth(view) => {
                    let previous = if let Some(Body::Synth(v)) = old {
                        Some(v)
                    } else {
                        None
                    };
                    view.draw(&mut frame, previous, trace, new_sweep);
                    self.trace = *trace;
                }
                Body::Hoover(view) => {
                    let previous = if let Some(Body::Hoover(v)) = old {
                        Some(v)
                    } else {
                        None
                    };
                    view.draw(&mut frame, previous, trace, new_sweep);
                    self.trace = *trace;
                }
                Body::Supersaw(view) => {
                    let previous = if let Some(Body::Supersaw(v)) = old {
                        Some(v)
                    } else {
                        None
                    };
                    view.draw(&mut frame, previous, trace, new_sweep);
                    self.trace = *trace;
                }
                Body::Guitar(view) => {
                    let previous = if let Some(Body::Guitar(v)) = old {
                        Some(v)
                    } else {
                        None
                    };
                    view.draw(&mut frame, previous, trace, new_sweep);
                    self.trace = *trace;
                }
                Body::Drums(kit) => drums::draw(
                    &mut frame,
                    &kit,
                    if let Some(Body::Drums(ref prev)) = old {
                        Some(prev)
                    } else {
                        None
                    },
                ),
                Body::Contours(program) => performance::contours(&mut frame, program),
                Body::Perform(view) => {
                    let previous = if let Some(Body::Perform(v)) = old {
                        Some(v)
                    } else {
                        None
                    };
                    view.draw(&mut frame, previous);
                }
                Body::Mixer(view) => view.draw(
                    &mut frame,
                    if let Some(Body::Mixer(ref prev)) = old {
                        Some(prev)
                    } else {
                        None
                    },
                ),
                Body::Sequence {
                    revision,
                    head,
                    queued,
                } => {
                    if let Some(Body::Sequence {
                        revision: r,
                        head: h,
                        queued: was_queued,
                    }) = old
                        && r == revision
                    {
                        controls.patterns.draw_playhead(&mut frame, ch, h, head);
                        if was_queued != queued {
                            controls.patterns.draw_length(&mut frame, ch, queued);
                        }
                    } else {
                        controls.patterns.draw(&mut frame, ch, head);
                        if queued {
                            controls.patterns.draw_length(&mut frame, ch, true);
                        }
                    }
                }
                Body::Help => help(&mut frame, controls.before_help, instrument),
            }
        }
        if matches!(body, Body::Bass(..))
            && (!matches!(old, Some(Body::Bass(..))) || self.trace != *trace)
        {
            scope(&mut frame, trace);
            self.trace = *trace;
        }
        if overlay && (!self.badge || changed) {
            badge(&mut frame, ch, instrument);
        }
        self.header = Some(header);
        self.footer = Some(footer);
        self.body = Some(body);
        self.badge = overlay;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_channels_and_expiring_the_badge_restores_each_page() {
        let mut controls = Controls::new();
        let meters = Meters::new();
        let mut cache = Display::new();
        let mut retained = [0; PIXELS];
        let mut fresh = [0; PIXELS];
        for page in [Page::Sound, Page::Mix, Page::Seq, Page::Help] {
            controls.page = page;
            for channel in 0..4 {
                controls.channel = channel;
                controls.overlay = 1;
                let sounding = [[255; 10]; 4];
                cache.draw(&mut retained, &mut controls, &meters, &FLAT, sounding);
                assert_eq!(controls.overlay, 0);
                let pixel = 35 * 480 + 3;
                assert_eq!(
                    retained[pixel],
                    scheme(controls.instrument(channel))
                        .to_rgb565()
                        .ink
                        .into_storage()
                );
                cache.draw(&mut retained, &mut controls, &meters, &FLAT, sounding);
                fresh.fill(0xbeef);
                Display::new().draw(&mut fresh, &mut controls, &meters, &FLAT, sounding);
                assert_eq!(retained.as_slice(), fresh.as_slice());
                // Mimic the SDK modifying the footer and the view after it
                // returns from our callback, then releasing softkey focus.
                retained[282 * 480 + 241] = 0xffff;
                retained[257 * 480 + 254] = 0xffff;
                cache.draw(&mut retained, &mut controls, &meters, &FLAT, sounding);
                assert_eq!(retained.as_slice(), fresh.as_slice());
            }
        }
    }

    #[test]
    fn performance_faders_and_scope_transitions_match_full_redraws() {
        use crate::performance::Bank;
        let mut c = Controls::new();
        let meters = Meters::new();
        let mut cache = Display::new();
        let mut retained = [0; PIXELS];
        let mut fresh = [0; PIXELS];
        let mut compare = |c: &mut Controls| {
            let automation = [[255; 10]; 4];
            cache.draw(&mut retained, c, &meters, &FLAT, automation);
            fresh.fill(0xbeef);
            Display::new().draw(&mut fresh, c, &meters, &FLAT, automation);
            assert_eq!(retained.as_slice(), fresh.as_slice());
        };
        for bank in Bank::ALL {
            c.page = Page::Perform(bank);
            compare(&mut c);
            c.settings.performance.edit(0, bank).values = bank.limits();
            compare(&mut c);
            c.settings.performance.edit(0, bank).on ^= true;
            compare(&mut c);
        }
        for page in [Page::Sound, Page::Contours, Page::Sound] {
            c.page = page;
            compare(&mut c);
        }
    }

    #[test]
    fn moving_synth_scope_preserves_the_channel_badge_until_it_expires() {
        for instrument in [
            Instrument::Mono,
            Instrument::Poly,
            Instrument::Hoover,
            Instrument::Guitar,
            Instrument::Supersaw,
        ] {
            check_synth_badge(instrument);
        }
    }

    fn check_synth_badge(instrument: Instrument) {
        let mut controls = Controls::new();
        controls.assign(0, instrument);
        controls.overlay = 2;
        let meters = Meters::new();
        let mut display = Display::new();
        let mut retained = [0; PIXELS];
        let mut fresh = [0; PIXELS];
        for trace in [FLAT, [127; crate::scope::WIDTH], FLAT] {
            let countdown = controls.overlay;
            let sounding = [[255; 10]; 4];
            display.draw(&mut retained, &mut controls, &meters, &trace, sounding);
            controls.overlay = countdown;
            fresh.fill(0xbeef);
            Display::new().draw(&mut fresh, &mut controls, &meters, &trace, sounding);
            assert!(
                retained == fresh,
                "scope redraw with badge timer {countdown}"
            );
        }
    }

    #[test]
    fn header_touch_respects_tab_and_status_boundaries() {
        assert_eq!(header_hit(-1, 9), None);
        assert_eq!(header_hit(0, 0), Some(0));
        assert_eq!(header_hit(35, 31), Some(0));
        assert_eq!(header_hit(36, 0), Some(1));
        assert_eq!(header_hit(143, 14), Some(3));
        assert_eq!(header_hit(144, 14), None);
        assert_eq!(header_hit(0, 32), None);
    }

    #[test]
    fn picker_browse_cancel_and_load_restore_the_underlying_page() {
        use crate::controls::Event;
        let mut controls = Controls::new();
        let meters = Meters::new();
        let mut display = Display::new();
        let mut retained = [0; PIXELS];
        let mut fresh = [0; PIXELS];
        for page in [Page::Sound, Page::Mix, Page::Seq] {
            controls.page = page;
            // Cancel the first choice with F2. Confirm the second with F6.
            use Instrument::{Tb303, Tr808};
            for (kind, id, value, expected) in [
                (3, 19, 0., Tb303),
                (4, 4, 1., Tb303),
                (3, 1, 0., Tb303),
                (3, 19, 0., Tb303),
                (4, 4, 1., Tb303),
                (3, 5, 0., Tr808),
                (3, 19, 0., Tr808),
                (4, 4, -1., Tr808),
                (3, 5, 0., Tb303),
            ] {
                controls.event(&Event {
                    kind,
                    id,
                    down: u8::from(kind == 3),
                    midi: [0; 3],
                    value,
                });
                assert_eq!(controls.picker.is_some(), id == 19 || kind == 4);
                assert_eq!(controls.instrument(0), expected);
                controls.overlay = 0;
                let values = [[255; 10]; 4];
                display.draw(&mut retained, &mut controls, &meters, &FLAT, values);
                fresh.fill(0xbeef);
                Display::new().draw(&mut fresh, &mut controls, &meters, &FLAT, values);
                assert!(retained == fresh, "frame mismatch after event {kind}/{id}");
            }
            assert!(controls.page == page);
        }
    }
}
