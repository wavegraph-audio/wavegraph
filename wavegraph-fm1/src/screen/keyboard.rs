//! SH-family performance panels and the M1's cursor-key/value-slider editor.
use super::{
    InstrumentStyle, PanelDisplay, Selector,
    controls::{Control, Reading},
};
use crate::{
    firmware::Labels,
    instrument::{MAX_CUTOFF_STEP, Part},
    organ,
    panel::Polyphony,
};
use fm1_graphics::{
    Rgb565,
    embedded_graphics::{
        prelude::{Point, Size},
        text::Alignment,
    },
};
use fm1_rticx::bsp::display::Error;
use wavegraph_polysynth::VoiceMode;

#[derive(Clone, Copy, Eq, PartialEq)]
struct Status {
    pitch: [u8; 4],
    velocity: u8,
    voices: u8,
    tap: &'static str,
    half: bool,
}

#[derive(Default)]
pub(super) struct Panel {
    program: Option<u8>,
    status: Option<Status>,
    organ: Option<organ::Controls>,
}

impl Panel {
    pub(super) async fn paint(
        &mut self,
        lcd: &mut PanelDisplay<'_>,
        pixels: &mut [[u8; 2]],
        selector: &Selector,
        labels: &Labels,
        entering: bool,
    ) -> Result<(), Error> {
        let organ = labels.focus == Part::Organ;
        let guitar = labels.focus == Part::Guitar;
        let mono = labels.focus == Part::Mono || guitar;
        let theme = InstrumentStyle::for_part(labels.focus).colors;
        let voice = labels.voice;
        let patch = voice.waveform;
        let voices = if mono {
            u8::from(voice.gate.note.is_some())
        } else {
            labels.poly_keys.iter().filter(|k| k.note.is_some()).count() as u8
        };
        let status = Status {
            pitch: voice.note_name(),
            velocity: voice.gate.note.map_or(0, |n| n.velocity),
            voices,
            tap: if !labels.voice_tap {
                "DAC"
            } else if organ {
                "ORG"
            } else if guitar {
                "GTR"
            } else {
                "VCA"
            },
            half: labels.half_gain,
        };
        if entering || self.program != Some(patch) {
            lcd.paint_bands(pixels, selector, (0, 0, 118, 40), theme.face, &|band| {
                band.title(labels.focus.name(), Point::new(6, 3), theme.ink);
                if organ || guitar {
                    band.rect(Point::new(4, 19), Size::new(110, 17), theme.surface);
                    band.label(
                        if guitar {
                            use wavegraph_core::Preset;
                            wavegraph_guitar::PRESETS[usize::from(patch)].name()
                        } else if patch == 0 {
                            "PROG  HOUSE"
                        } else {
                            "PROG  ANALOG"
                        },
                        Point::new(9, 22),
                        Alignment::Left,
                        theme.ink,
                    );
                } else {
                    band.slide_switch(Point::new(24, 28), patch, 3, theme);
                    band.label(
                        core::str::from_utf8(voice.mono_waveform().1).expect("wave name"),
                        Point::new(50, 22),
                        Alignment::Left,
                        theme.ink,
                    );
                }
            })
            .await?;
            self.program = Some(patch);
        }
        if entering || self.status != Some(status) {
            let pitch = core::str::from_utf8(&status.pitch).expect("pitch");
            let status_line =
                if organ && status.voices == 0 && matches!(labels.mode, VoiceMode::Chord(_)) {
                    panel_format!(24; "{} TAP ONE KEY", labels.channel.label())
                } else {
                    panel_format!(24; "{} {}  V{}", labels.channel.label(), pitch, status.velocity)
                }
                .expect("short status");
            lcd.paint_bands(pixels, selector, (118, 0, 110, 40), theme.face, &|band| {
                band.label(&status_line, Point::new(120, 3), Alignment::Left, theme.ink);
                band.label(
                    status.tap,
                    Point::new(121, 22),
                    Alignment::Left,
                    theme.muted,
                );
                band.label(
                    if status.half { "HALF" } else { "FULL" },
                    Point::new(144, 22),
                    Alignment::Left,
                    theme.muted,
                );
                for i in 0..if mono { 1 } else { 4 } {
                    let x = 181 + 10 * i32::from(i);
                    band.rect(
                        Point::new(x, 25),
                        Size::new(6, 4),
                        if i < voices {
                            Rgb565::new(31, 15, 6)
                        } else {
                            theme.surface
                        },
                    );
                }
            })
            .await?;
            self.status = Some(status);
        }
        if organ && (entering || self.organ != Some(labels.organ)) {
            let (knob, value, units) = labels.organ.readout();
            let (step, max) = labels.organ.slider();
            let knob = core::str::from_utf8(knob.trim_ascii_end()).expect("parameter");
            let units = core::str::from_utf8(units.trim_ascii_end()).expect("unit");
            let display = panel_format!(28; "{} {} {}", knob, value, units).expect("M1 display");
            let mode =
                panel_format!(16; "EDIT {}", Polyphony::label(labels.mode)).expect("voice mode");
            lcd.paint_bands(pixels, selector, (0, 184, 240, 56), theme.face, &|band| {
                band.label("VALUE", Point::new(22, 185), Alignment::Center, theme.ink);
                band.fader(Point::new(22, 200), step, max, 31, theme);
                band.rect(Point::new(48, 186), Size::new(187, 22), theme.surface);
                band.rect(
                    Point::new(50, 188),
                    Size::new(183, 18),
                    Rgb565::new(17, 43, 17),
                );
                band.label(
                    &display,
                    Point::new(55, 192),
                    Alignment::Left,
                    Rgb565::new(2, 7, 4),
                );
                band.label(
                    &mode,
                    Point::new(229, 192),
                    Alignment::Right,
                    Rgb565::new(2, 7, 4),
                );
                for (i, label) in ["1 TONE", "2 PERC", "3 DECAY", "4 REL"]
                    .into_iter()
                    .enumerate()
                {
                    let x = 69 + i as i32 * 47;
                    let lit = i == labels.organ.last as usize;
                    band.rect(Point::new(x - 11, 212), Size::new(22, 9), theme.surface);
                    band.rect(
                        Point::new(x - 8, 213),
                        Size::new(16, 2),
                        if lit {
                            Rgb565::new(31, 14, 8)
                        } else {
                            theme.muted
                        },
                    );
                    band.label(
                        label,
                        Point::new(x, 225),
                        Alignment::Center,
                        if lit { theme.accent } else { theme.ink },
                    );
                }
            })
            .await?;
            self.organ = Some(labels.organ);
        }
        Ok(())
    }
}

pub(super) fn synth_controls(labels: &Labels) -> [Control; 3] {
    [
        Control::new(
            "1 VCF FREQ",
            labels.voice.cutoff_step,
            MAX_CUTOFF_STEP,
            Reading::Hertz(labels.voice.cutoff_hz()),
        ),
        Control::new(
            "2 VCF ENV",
            labels.filter_depth,
            100,
            Reading::Percent(labels.filter_depth),
        ),
        Control::new(
            "3 VCO SHAPE",
            labels.osc_shape,
            100,
            Reading::Percent(labels.osc_shape),
        ),
    ]
}
