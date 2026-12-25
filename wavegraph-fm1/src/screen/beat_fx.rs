//! One BEATS display and control layout for every beat effect.
use super::{BAND, PanelColors, WIDTH, lettering::GRID as FACE, mixer::Band};
use crate::{
    firmware::{Labels, Motion},
    fx::{BeatEffect, FilterSettings},
    instrument::Part,
    panel::{Channel, View},
};
use core::ops::Range;
use fm1_graphics::{
    Rgb565,
    embedded_graphics::{
        prelude::{Point, Size},
        text::Alignment,
    },
};
use fm1_rticx::{
    bsp::display::{Display, Error, SIZE},
    time::Clock,
};
use wavegraph_fx::{BeatDivision, FILTER_PATTERNS, FilterMode, StepPattern};
use wavegraph_ui::{embedded::rgb565, palette::rack};

pub(super) const SCOPE: Range<u16> = 216..SIZE;
pub(super) const ECHO_GUIDE: &str = "ALGO: ECHO/SPIRAL  WHITE: SEND STEPS";

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Panel {
    pub(super) effect: BeatEffect,
    channel: Channel,
    pub(super) part: Part,
    beats: BeatDivision,
    bpm: u16,
    return_enabled: bool,
    spiral: bool,
    echo_input_open: bool,
    slicer_enabled: bool,
    filter: FilterSettings,
    target: Option<Channel>,
    values: [u8; 3],
    steps: StepPattern,
    playhead: Option<u8>,
}

impl Panel {
    fn effect_ink(&self) -> Rgb565 {
        rgb565(match self.effect {
            BeatEffect::Echo => rack::DELAY,
            BeatEffect::Filter | BeatEffect::Flanger | BeatEffect::Slicer => rack::EQ,
        })
    }

    pub(super) fn new(effect: BeatEffect, labels: &Labels, motion: &Motion) -> Self {
        let fx = labels.fx;
        let percent = |v| u8::try_from((u16::from(v) * 100 + 64) / 128).expect("percentage");
        let slicer = fx.slicers[labels.channel.index()];
        let values = match effect {
            BeatEffect::Filter => [0; 3],
            BeatEffect::Slicer => [percent(slicer.depth), 0, 0],
            BeatEffect::Echo => [
                percent(labels.mixer.0[labels.channel.index()].delay),
                fx.feedback,
                percent(fx.delay.wet),
            ],
            BeatEffect::Flanger => [
                percent(fx.beat_flanger.mix),
                u8::try_from((u16::from(fx.beat_flanger.feedback) * 75 + 64) / 128)
                    .expect("feedback percent"),
                percent(fx.beat_flanger.depth),
            ],
        };
        Self {
            effect,
            channel: labels.channel,
            part: labels.focus,
            beats: fx.beats,
            bpm: labels.seq.transport.bpm,
            return_enabled: fx.delay.enabled,
            spiral: effect == BeatEffect::Echo && fx.spiral,
            echo_input_open: fx.echo_input_open,
            slicer_enabled: slicer.enabled,
            filter: fx.filters[labels.channel.index()],
            target: fx.flanger_target,
            values,
            steps: labels.beat_steps,
            playhead: match effect {
                BeatEffect::Echo => motion.position.map(|p| p.step & 15),
                BeatEffect::Flanger | BeatEffect::Slicer | BeatEffect::Filter => {
                    Some(motion.beat_step)
                }
            },
        }
    }

    pub(super) async fn paint(
        self,
        lcd: &mut Display,
        clock: &mut Clock,
        pixels: &mut [[u8; 2]; BAND * WIDTH],
        theme: &PanelColors,
        previous: Option<Self>,
    ) -> Result<(), Error> {
        let mut lcd = lcd.as_async(clock)?;
        for y in (0..SCOPE.start).step_by(BAND) {
            if previous.is_some_and(|old| match y {
                0..16 => old.channel == self.channel,
                16..32 => {
                    old.effect == self.effect
                        && old.spiral == self.spiral
                        && old.channel == self.channel
                        && (self.effect != BeatEffect::Filter
                            || old.filter.pick.edited() == self.filter.pick.edited())
                }
                32..80 => old.beats == self.beats,
                80..104 => {
                    old.bpm == self.bpm
                        && (old.effect == BeatEffect::Filter) == (self.effect == BeatEffect::Filter)
                }
                104..176 if self.effect == BeatEffect::Filter => {
                    old.effect == self.effect
                        && old.filter.pick.rhythm == self.filter.pick.rhythm
                        && old.filter.controls() == self.filter.controls()
                }
                104..152 => old.effect == self.effect && old.values == self.values,
                152..176 => old.effect == self.effect,
                176..200 => true,
                _ => {
                    old.effect == self.effect
                        && old.spiral == self.spiral
                        && old.return_enabled == self.return_enabled
                        && old.echo_input_open == self.echo_input_open
                        && old.slicer_enabled == self.slicer_enabled
                        && old.filter.pick.enabled == self.filter.pick.enabled
                        && old.target == self.target
                        && old.channel == self.channel
                }
            }) {
                continue;
            }
            // Preserve the overload lamp on partial header updates.
            let width = if previous.is_some() && y < 16 {
                SIZE - 12
            } else {
                SIZE
            };
            let mut band = Band::new(pixels, 0, y, width, BAND as u16, theme.face);
            match y {
                0..32 => {
                    band.fx_tabs(self.channel, View::BeatFx(self.effect), theme);
                    band.title(
                        match self.effect {
                            BeatEffect::Filter if self.filter.pick.edited() => {
                                "SELECT: PCF / EDITED"
                            }
                            BeatEffect::Filter => "SELECT: PCF",
                            BeatEffect::Slicer => "SELECT: SLICER",
                            BeatEffect::Echo if self.spiral => "SELECT: SPIRAL",
                            BeatEffect::Echo => "SELECT: SHARED ECHO",
                            BeatEffect::Flanger => "SELECT: FLANGER",
                        },
                        Point::new(29, 17),
                        self.effect_ink(),
                    );
                    band.label(
                        self.part.name(),
                        Point::new(235, 19),
                        Alignment::Right,
                        theme.ink,
                    );
                }
                32..80 => {
                    band.rect(Point::new(7, 32), Size::new(226, 48), theme.surface);
                    band.label(
                        "KNOB 1 / SHARED BEAT TIME",
                        Point::new(120, 33),
                        Alignment::Center,
                        theme.ink,
                    );
                    beat_value(&mut band, y, self.beats, theme.accent);
                }
                80..104 => {
                    let bpm = panel_format!(18; "MASTER  {} BPM", self.bpm).expect("tempo");
                    let line = if self.effect == BeatEffect::Filter {
                        band.label(
                            "WHITE: 16 STEPS    BLACK 1-8: RHYTHMS",
                            Point::new(120, 93),
                            Alignment::Center,
                            theme.ink,
                        );
                        81
                    } else {
                        86
                    };
                    band.label(&bpm, Point::new(8, line), Alignment::Left, theme.ink);
                    band.label(
                        "TAP FX: CHANNEL FX",
                        Point::new(232, line),
                        Alignment::Right,
                        theme.ink,
                    );
                }
                104..176 if self.effect == BeatEffect::Filter => {
                    self.filter_panel(&mut band, y, theme)
                }
                104..152 => {
                    if self.effect == BeatEffect::Slicer {
                        band.label(
                            "LIT: PASS",
                            Point::new(155, 109),
                            Alignment::Center,
                            theme.ink,
                        );
                        band.label(
                            "DARK: ATTENUATE",
                            Point::new(155, 128),
                            Alignment::Center,
                            theme.ink,
                        );
                    }
                    let (first, last) = match self.effect {
                        BeatEffect::Echo => ("2 SEND", "4 RETURN"),
                        BeatEffect::Flanger => ("2 MIX", "4 SWEEP"),
                        BeatEffect::Slicer => ("2 DEPTH", ""),
                        BeatEffect::Filter => unreachable!(),
                    };
                    for ((x, label), value) in [(42, first), (120, "3 FEEDBACK"), (198, last)]
                        .into_iter()
                        .zip(self.values)
                        .take(if self.effect == BeatEffect::Slicer {
                            1
                        } else {
                            3
                        })
                    {
                        band.label(label, Point::new(x, 109), Alignment::Center, theme.ink);
                        let max = match (x, self.effect) {
                            (120, BeatEffect::Flanger) => 75,
                            (120, BeatEffect::Echo) => wavegraph_fx::Delay::MAX_FEEDBACK,
                            _ => 100,
                        };
                        band.knob(
                            Point::new(x - 14, 134),
                            value,
                            max,
                            [theme.surface, theme.muted, self.effect_ink()],
                        );
                        let readout = panel_format!(4; "{}%", value).expect("percentage");
                        band.label(
                            &readout,
                            Point::new(x + 13, 130),
                            Alignment::Center,
                            self.effect_ink(),
                        );
                    }
                }
                152..176 => band.label(
                    match self.effect {
                        BeatEffect::Echo => ECHO_GUIDE,
                        BeatEffect::Slicer => "16 WHITE KEYS: TOGGLE STEPS",
                        BeatEffect::Flanger => "LFO SWEEP / ONE CYCLE",
                        BeatEffect::Filter => unreachable!(),
                    },
                    Point::new(120, 155),
                    Alignment::Center,
                    theme.ink,
                ),
                176..200 => (),
                _ => {
                    let routed;
                    let status = match self.effect {
                        BeatEffect::Filter if self.filter.pick.enabled => "ON / SEL BYPASS",
                        BeatEffect::Filter => "OFF / SEL APPLY",
                        BeatEffect::Slicer if self.slicer_enabled => "ON / SEL BYPASS",
                        BeatEffect::Slicer => "OFF / SEL APPLY",
                        BeatEffect::Echo if !self.return_enabled => "RETURN MUTED / SEL ENABLE",
                        BeatEffect::Echo if self.echo_input_open => "SEND OPEN / SEL CLOSE",
                        BeatEffect::Echo => "SEND CLOSED / SEL OPEN",
                        BeatEffect::Flanger if self.target == Some(self.channel) => {
                            "ON / SEL BYPASS"
                        }
                        BeatEffect::Flanger => match self.target {
                            Some(target) => {
                                routed = panel_format!(32; "ON {} / SEL MOVE HERE", target.label())
                                    .expect("fixed channel label");
                                routed.as_str()
                            }
                            None => "SEL APPLY TO THIS CHANNEL",
                        },
                    };
                    band.label(
                        match self.effect {
                            BeatEffect::Echo if self.spiral => "SPIRAL OUT",
                            BeatEffect::Echo => "ECHO RETURN",
                            BeatEffect::Flanger => "FLANGER OUT",
                            BeatEffect::Slicer => "SLICER OUT / CYCLE",
                            BeatEffect::Filter => "PCF OUT",
                        },
                        Point::new(4, 201),
                        Alignment::Left,
                        self.effect_ink(),
                    );
                    band.label(status, Point::new(236, 201), Alignment::Right, theme.ink);
                }
            }
            lcd.write_rect_buffered(0, y, width, BAND as u16, band.pixels.as_flattened())
                .await?;
        }
        // A moving playhead updates only the old and new keys (220 pixels each).
        for step in 0..16 {
            let state = self.key_state(step);
            if previous.is_some_and(|old| old.effect == self.effect && old.key_state(step) == state)
            {
                continue;
            }
            let x = 10 + 13 * u16::from(step) + 4 * u16::from(step / 4);
            let mut key = Band::new(pixels, 0, 0, 11, 20, theme.face);
            self.step_key(&mut key, theme, state);
            lcd.write_rect_buffered(x, 176, 11, 20, key.pixels.as_flattened())
                .await?;
        }
        lcd.flush().await
    }

    fn filter_panel(&self, band: &mut Band<'_>, y: u16, theme: &PanelColors) {
        let f = self.filter;
        match y {
            104..128 => {
                let controls = f.controls();
                let cutoff = panel_format!(7; "{}Hz", controls.cutoff_hz).expect("cutoff");
                let percent = |v| (u16::from(v) * 100 + 64) / 128;
                let q = panel_format!(4; "{}%", percent(f.resonance)).expect("resonance");
                let env = panel_format!(4; "{}%", percent(f.amount)).expect("amount");
                for (x, name, value, position, max) in [
                    (
                        40,
                        "2 CUTOFF",
                        cutoff.as_str(),
                        f.cutoff,
                        crate::instrument::MAX_CUTOFF_STEP,
                    ),
                    (120, "3 RES", q.as_str(), f.resonance, 128),
                    (200, "4 ENV", env.as_str(), f.amount, 128),
                ] {
                    band.small_knob(
                        Point::new(x - 26, 115),
                        position,
                        max,
                        [theme.surface, theme.muted, self.effect_ink()],
                    );
                    band.label(name, Point::new(x + 6, 104), Alignment::Center, theme.ink);
                    band.label(
                        value,
                        Point::new(x + 6, 116),
                        Alignment::Center,
                        self.effect_ink(),
                    );
                }
            }
            128..160 => {
                let row = usize::from((y - 128) / 16);
                let top = 128 + i32::try_from(row * 16).expect("two rows");
                for col in 0..4 {
                    let index = row * 4 + col;
                    let left = i32::try_from(col * 60).expect("four columns");
                    let ink = if index == usize::from(f.pick.rhythm) {
                        band.rect(Point::new(left, top), Size::new(60, 16), self.effect_ink());
                        rgb565(rack::INK)
                    } else {
                        theme.ink
                    };
                    band.label(
                        FILTER_PATTERNS[index].name,
                        Point::new(left + 30, top + 3),
                        Alignment::Center,
                        ink,
                    );
                }
            }
            _ => {
                let mode = match f.pick.mode {
                    FilterMode::LowPass => "LP",
                    FilterMode::BandPass => "BP",
                };
                let detail = panel_format!(40; "BLACK 9/10: {}   ALG DECAY {}ms", mode, f.decay_ms)
                    .expect("filter legend");
                band.label(&detail, Point::new(120, 162), Alignment::Center, theme.ink);
            }
        }
    }

    fn key_state(&self, step: u8) -> (u8, bool) {
        let current = self.playhead == Some(step);
        if self.effect == BeatEffect::Filter {
            return (self.filter.pick.accent(step), current);
        }
        let active = if self.effect == BeatEffect::Flanger {
            current
        } else {
            self.steps.active(step)
        };
        (if active { 127 } else { 0 }, current)
    }

    fn step_key(&self, band: &mut Band<'_>, theme: &PanelColors, (strength, current): (u8, bool)) {
        let active = strength != 0;
        let accent = self.effect_ink();
        let cap = if active { accent } else { theme.surface };
        band.rect(Point::zero(), Size::new(11, 14), rgb565(rack::EDGE));
        band.rect(Point::new(1, 1), Size::new(9, 12), cap);
        band.rect(Point::new(2, 4), Size::new(7, 5), rgb565(rack::INK));
        if active {
            band.rect(
                Point::new(3, 5),
                Size::new(u32::from(strength).div_ceil(26), 3),
                accent,
            );
        }
        if current {
            band.rect(Point::new(0, 17), Size::new(11, 3), rgb565(rack::LIVE));
        }
    }
}

// This reserved field has the same center and glyph size on every Beat FX page.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The longest fraction is four 24-pixel glyphs centered on the 240-pixel LCD"
)]
fn beat_value(band: &mut Band<'_>, y: u16, beats: BeatDivision, ink: Rgb565) {
    let label = beats.label();
    let left = (WIDTH - label.len() * 24) / 2;
    for (i, c) in label.bytes().enumerate() {
        let glyph = FACE.glyph(c);
        for (row, pixels) in band.pixels.chunks_exact_mut(WIDTH).enumerate() {
            let Some(dy) = (usize::from(y) + row).checked_sub(44).filter(|&v| v < 32) else {
                continue;
            };
            for x in 0..24 {
                super::lettering::blend(
                    &mut pixels[left + i * 24 + x],
                    ink,
                    glyph.coverage(x / 2, dy / 2),
                );
            }
        }
    }
}
