//! SH-family and Guitar performance panels.
use super::{
    InstrumentStyle, PanelDisplay, Selector,
    controls::{Control, Reading},
};
use crate::{
    firmware::Labels,
    instrument::{GuitarMode, MAX_CUTOFF_STEP, Part},
};
use fm1_graphics::{
    Rgb565,
    embedded_graphics::{
        prelude::{Point, Size},
        text::Alignment,
    },
};
use fm1_rticx::bsp::display::Error;
use wavegraph_monosynth::{PwmRate, Waveform};

#[derive(Clone, Copy, Eq, PartialEq)]
struct Status {
    pitch: [u8; 4],
    velocity: u8,
    voices: u8,
    slots: u8,
    tap: &'static str,
    half: bool,
}

#[derive(Default)]
pub(super) struct Panel {
    program: Option<(u8, GuitarMode)>,
    status: Option<Status>,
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
        let guitar = labels.focus == Part::Guitar;
        let mono =
            labels.focus == Part::Mono || (guitar && labels.guitar_mode == GuitarMode::Slide);
        let theme = InstrumentStyle::for_part(labels.focus).colors;
        let voice = labels.voice;
        let patch = voice.waveform;
        let program = (patch, labels.guitar_mode);
        let voices = if mono {
            u8::from(voice.gate.note.is_some())
        } else {
            labels.poly_keys.iter().filter(|k| k.note.is_some()).count() as u8
        };
        let status = Status {
            pitch: voice.note_name(),
            velocity: voice.gate.note.map_or(0, |n| n.velocity),
            voices,
            slots: if mono { 1 } else { 4 },
            tap: if !labels.voice_tap {
                "DAC"
            } else if guitar {
                "GTR"
            } else {
                "VCA"
            },
            half: labels.half_gain,
        };
        if entering || self.program != Some(program) {
            lcd.paint_bands(pixels, selector, (0, 0, 118, 40), theme.face, &|band| {
                band.title(labels.focus.name(), Point::new(6, 3), theme.ink);
                if guitar {
                    use wavegraph_core::Preset;
                    band.rect(Point::new(4, 19), Size::new(110, 17), theme.surface);
                    band.label(
                        wavegraph_guitar::PRESETS[usize::from(patch)].name(),
                        Point::new(9, 22),
                        Alignment::Left,
                        theme.ink,
                    );
                    band.label("EDIT", Point::new(47, 22), Alignment::Left, theme.muted);
                    band.label(
                        labels.guitar_mode.label(),
                        Point::new(109, 22),
                        Alignment::Right,
                        theme.selected.fill,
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
            self.program = Some(program);
        }
        if entering || self.status != Some(status) {
            let pitch = core::str::from_utf8(&status.pitch).expect("pitch");
            let status_line =
                panel_format!(24; "{} {}  V{}", labels.channel.label(), pitch, status.velocity)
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
                for i in 0..status.slots {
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
        Ok(())
    }
}

pub(super) fn synth_controls(labels: &Labels) -> [Control; 4] {
    // Keep the same four column bounds as the waveform changes. The
    // strip can then repaint just the labels and faders that changed.
    let square = labels.voice.mono_waveform().0 == Waveform::Square;
    let rate = labels.pwm_rate;
    let moving = square && rate != PwmRate::OFF;
    [
        Control::new(
            "1 CUTOFF",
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
            if moving { "3 PWM AMT" } else { "3 SHAPE" },
            labels.osc_shape,
            100,
            Reading::Percent(labels.osc_shape),
        ),
        Control::new(
            "4 PWM",
            if square { rate.index() } else { 0 },
            PwmRate::MAX_INDEX,
            if !square {
                Reading::Text("SQ ONLY")
            } else if moving {
                Reading::TenthsHz(rate.tenths_hz())
            } else {
                Reading::Text("OFF")
            },
        ),
    ]
}
