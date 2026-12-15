//! Physical controls drawn into the same small DMA strips as the scope faceplate.
use super::{InstrumentStyle, Labels, PanelColors, PanelDisplay, Selector, mixer::Band};
use crate::{instrument::Part, panel::View};
use core::fmt::Write;
use fm1_graphics::{
    Rgb565,
    embedded_graphics::{
        prelude::{Point, Size},
        text::Alignment,
    },
};
use fm1_rticx::bsp::display::{Error, SIZE};
use heapless::String;

pub(super) const TOP: u16 = 192;
pub(super) const PERFORMANCE_TOP: u16 = 176;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Reading {
    Number(u16),
    Semitones(i8),
    Percent(u8),
    Hertz(u16),
    Time(u32),
    Text(&'static str),
}

impl Reading {
    pub(super) fn text(self, buf: &mut String<12>) -> &str {
        let buf = buf.as_mut_view();
        match self {
            Self::Text(s) => return s,
            Self::Number(v) => write!(buf, "{v}"),
            Self::Semitones(v) => write!(buf, "{v:+} st"),
            Self::Percent(v) => write!(buf, "{v}%"),
            Self::Hertz(v) => write!(buf, "{v} Hz"),
            Self::Time(us) if us != 0 && us.is_multiple_of(1_000_000) => {
                write!(buf, "{} s", us / 1_000_000)
            }
            Self::Time(us) if us.is_multiple_of(1_000) => {
                write!(buf, "{} ms", us / 1_000)
            }
            Self::Time(us) => write!(buf, "{us} us"),
        }
        .expect("short panel reading");
        buf.as_str()
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Actuator {
    Fader,
    Dial,
    Switch,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Control {
    pub(super) label: &'static str,
    pub(super) setting: u8,
    pub(super) max: u8,
    pub(super) reading: Reading,
    actuator: Actuator,
}

impl Control {
    pub(super) fn new(label: &'static str, setting: u8, max: u8, reading: Reading) -> Self {
        Self {
            label,
            setting,
            max,
            reading,
            actuator: Actuator::Fader,
        }
    }

    pub(super) fn raw(label: &'static str, setting: u8, max: u8) -> Self {
        Self::new(label, setting, max, Reading::Number(u16::from(setting)))
    }

    pub(super) fn time(label: &'static str, us: u32, steps: &[u32]) -> Self {
        let last = steps.len() - 1;
        let step = steps.partition_point(|&t| t < us).min(last);
        Self::new(label, step as u8, last as u8, Reading::Time(us))
    }

    pub(super) fn with(mut self, actuator: Actuator) -> Self {
        self.actuator = actuator;
        self
    }
}

impl Band<'_> {
    /// A recessed, graduated rail and a cap with a bright index across its center.
    #[inline(never)]
    pub(super) fn fader(
        &mut self,
        top: Point,
        setting: u8,
        max: u8,
        travel: u8,
        theme: &PanelColors,
    ) {
        let recess = Rgb565::new(1, 2, 2);
        let length = u32::from(travel);
        self.rect(
            top + Point::new(-2, -2),
            Size::new(5, length + 5),
            theme.muted,
        );
        self.rect(top + Point::new(-1, -2), Size::new(3, length + 5), recess);
        for i in 0..=4 {
            self.rect(
                top + Point::new(-11, i * i32::from(travel) / 4),
                Size::new(if i % 2 == 0 { 6 } else { 3 }, 1),
                theme.muted,
            );
        }
        let y = i32::from(travel) * i32::from(max - setting.min(max)) / i32::from(max.max(1));
        let cap = top + Point::new(-7, y - 3);
        self.rect(cap, Size::new(15, 7), recess);
        self.rect(cap + Point::new(1, 0), Size::new(13, 1), theme.muted);
        self.rect(cap + Point::new(1, 3), Size::new(13, 2), theme.ink);
    }

    /// A row of detents with a single actuator centered over its setting.
    #[inline(never)]
    pub(super) fn slide_switch(
        &mut self,
        center: Point,
        setting: u8,
        max: u8,
        theme: &PanelColors,
    ) {
        let travel = 30;
        self.rect(
            center + Point::new(-18, -2),
            Size::new(37, 5),
            theme.surface,
        );
        for i in 0..=max {
            let x = i32::from(i) * travel / i32::from(max.max(1)) - travel / 2;
            self.rect(center + Point::new(x, -6), Size::new(1, 3), theme.muted);
            if i == setting {
                self.rect(center + Point::new(x - 3, -3), Size::new(7, 8), theme.ink);
                self.rect(center + Point::new(x, -2), Size::new(1, 5), theme.face);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Strip {
    previous: [Option<Control>; 4],
}

impl Strip {
    pub(super) async fn paint(
        &mut self,
        display: &mut PanelDisplay<'_>,
        pixels: &mut [[u8; 2]],
        selector: &Selector,
        labels: &Labels,
        controls: &[Control],
    ) -> Result<(), Error> {
        let theme = InstrumentStyle::for_part(labels.focus).colors;
        let top = if labels.view == View::Envelope {
            TOP
        } else {
            PERFORMANCE_TOP
        };
        let travel = (SIZE - top - 30) as u8;
        let width = SIZE / controls.len() as u16;
        for (i, &control) in controls.iter().enumerate() {
            if self.previous[i] == Some(control) {
                continue;
            }
            let x = i as u16 * width;
            let center = i32::from(x + width / 2);
            let mut buf = String::new();
            let value = control.reading.text(&mut buf);
            display
                .paint_bands(
                    pixels,
                    selector,
                    (x, top, width, SIZE - top),
                    theme.face,
                    &|band| {
                        let top = i32::from(top);
                        let membrane = labels.focus == Part::Fm;
                        let offset = if membrane { 2 } else { 0 };
                        band.rect(
                            Point::new(i32::from(x + offset), top + 1),
                            Size::new(u32::from(width - 2 * offset), if membrane { 12 } else { 1 }),
                            if membrane { theme.accent } else { theme.muted },
                        );
                        band.label(
                            control.label,
                            Point::new(center, top + 2),
                            Alignment::Center,
                            if membrane { theme.face } else { theme.ink },
                        );
                        let mid = Point::new(center, top + 16 + i32::from(travel) / 2);
                        match control.actuator {
                            Actuator::Fader => band.fader(
                                Point::new(center, top + 16),
                                control.setting,
                                control.max,
                                travel,
                                theme,
                            ),
                            Actuator::Dial => {
                                for (dx, dy) in [(-13, 4), (-10, -9), (0, -13), (10, -9), (13, 4)] {
                                    band.rect(
                                        mid + Point::new(dx, dy),
                                        Size::new(1, 2),
                                        theme.muted,
                                    );
                                }
                                band.knob(
                                    mid,
                                    control.setting,
                                    control.max,
                                    [theme.surface, theme.muted, theme.accent],
                                );
                            }
                            Actuator::Switch => {
                                band.slide_switch(mid, control.setting, control.max, theme)
                            }
                        }
                        band.label(
                            value,
                            Point::new(center, i32::from(SIZE) - 10),
                            Alignment::Center,
                            theme.accent,
                        );
                    },
                )
                .await?;
            self.previous[i] = Some(control);
        }
        Ok(())
    }
}

pub(super) fn envelope(part: Part, adsr: wavegraph_envelopes::adsr::Adsr) -> [Control; 4] {
    use wavegraph_envelopes::adsr::TIMES_US as TIMES;
    // The FM and sampler programs use the full shared time table. The SH
    // controls stop at four seconds on attack, and the M1 release is linear.
    let (attack, decay): (&[u32], &[u32]) = match part {
        Part::Fm | Part::Sampler => (&TIMES, &TIMES),
        Part::Organ => (&TIMES[..=34], &TIMES),
        _ => (&TIMES[1..=34], &TIMES[2..]),
    };
    let release = if part == Part::Organ {
        Control::new(
            "4 RELEASE",
            (adsr.release_us / 5_000) as u8,
            200,
            Reading::Time(adsr.release_us),
        )
    } else {
        Control::time("4 RELEASE", adsr.release_us, decay)
    };
    [
        Control::time("1 ATTACK", adsr.attack_us, attack),
        Control::time("2 DECAY", adsr.decay_us, decay),
        Control::new(
            "3 SUSTAIN",
            adsr.sustain_percent,
            100,
            Reading::Percent(adsr.sustain_percent),
        ),
        release,
    ]
}
