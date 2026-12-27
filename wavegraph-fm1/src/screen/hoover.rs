//! Graphite rack face with a blue stripe and a luminous Alpha-style readout.
use super::*;
use crate::instrument::HooverPage;
const STYLE: WaveformStyle = style::waveform(&style::HOOVER);
const LCD: Rgb565 = STYLE.trace;
const STRIPE: Rgb565 = style::HOOVER.accent;
impl Screen {
    pub(super) async fn paint_hoover_env(
        &mut self,
        lcd: &mut PanelDisplay<'_>,
        labels: &Labels,
    ) -> Result<(), Error> {
        let mut p = labels.hoover;
        let target = labels.hoover_page;
        let page = Page::HooverEnvelope(labels.channel, p, target);
        let previous = self.page.replace(page);
        if previous == Some(page) {
            return Ok(());
        }
        if !matches!(previous, Some(Page::HooverEnvelope(..))) {
            // The invalidated full-width plot paints every pixel on entry.
            self.change_view(STYLE.background);
        }
        let segments = p.display_segments();
        let total = segments.iter().map(|s| s.0).sum::<usize>();
        let trace = core::array::from_fn(|x| {
            let mut pos = x * total / (WIDTH - 1);
            let mut level = 0;
            for (width, dest) in segments {
                let to = i32::from(dest);
                if pos < width {
                    level += (to - level) * pos as i32 / width as i32;
                    break;
                }
                pos -= width;
                level = to;
            }
            (172 - level) as u8
        });
        self.plot
            .paint(lcd, self.strip, (0, 0), STYLE, &trace)
            .await?;
        self.text.text(0, 0, b"HOOVER  DCO VCF VCA", LCD);
        self.text.text(0, 1, b"SEL TIME LVL DCO MOD", STRIPE);
        let (columns, names) = match target {
            HooverPage::Times => (4..8, ["1 T1", "2 T2", "3 T3", "4 T4"]),
            HooverPage::Levels => (9..12, ["1 L1", "2 L2", "3 L3", "4 RESO"]),
            HooverPage::Dco => (13..16, ["1 PULSE", "2 SAW", "3 SUB", "4 SUB LVL"]),
            HooverPage::Tone => (17..20, ["1 HPF", "2 VCF ENV", "3 PWM RATE", "4 NOISE"]),
        };
        self.text.highlight(1, columns, style::HOOVER.selected);
        use controls::{Actuator, Control};
        let knobs = target.knobs(&mut p).map(|(value, max)| (*value, max));
        let controls: [_; 4] = core::array::from_fn(|i| {
            let (value, max) = knobs[i];
            let c = Control::raw(names[i], value, max);
            if max <= 5 {
                c.with(Actuator::Switch)
            } else {
                c
            }
        });
        self.text.text(8, 11, labels.channel.label(), STRIPE);
        self.controls
            .paint(lcd, self.strip, self.selector, labels, &controls)
            .await?;
        self.text.paint_panel(lcd).await
    }
}

pub(super) async fn header(
    lcd: &mut PanelDisplay<'_>,
    pixels: &mut [[u8; 2]],
    selector: &mut Selector,
    labels: &Labels,
) -> Result<(), Error> {
    use fm1_graphics::embedded_graphics::{
        prelude::{Point, Size},
        text::Alignment,
    };
    let ink = Rgb565::new(2, 8, 5);
    for y in (0..40).step_by(BAND) {
        let mut band = mixer::Band::new(pixels, 0, y, 228, BAND as u16, STYLE.background);
        band.rect(Point::new(0, 34), Size::new(228, 3), STRIPE);
        band.title("HOOVER", Point::new(8, 5), palette::WHITE);
        band.label(
            match labels.mode {
                VoiceMode::Poly => "POLY SYNTH",
                mode => crate::panel::Polyphony::label(mode),
            },
            Point::new(9, 21),
            Alignment::Left,
            STRIPE,
        );
        band.rect(Point::new(98, 5), Size::new(105, 24), LCD);
        // ALGORITHM recalls the displayed tone, like the Alpha Dial beside the LCD.
        band.knob(
            Point::new(216, 17),
            labels.voice.waveform,
            3,
            [STYLE.background, style::HOOVER.muted, style::HOOVER.ink],
        );
        band.label(
            wavegraph_hoover::Patch::PRESETS[usize::from(labels.voice.waveform)].0,
            Point::new(105, 12),
            Alignment::Left,
            ink,
        );
        band.label(
            labels.channel.label(),
            Point::new(198, 12),
            Alignment::Right,
            ink,
        );
        band.mask(
            Point::new(72, 1),
            lettering::HOOVER,
            0,
            [style::HOOVER.ink; 2],
        );
        band.compose(selector);
        lcd.write_rect(0, y, 228, BAND as u16, band.pixels).await?;
    }
    lcd.flush().await
}

pub(super) fn controls(mut p: wavegraph_hoover::Patch) -> [controls::Control; 4] {
    use controls::{Actuator, Control};
    let labels = ["1 CUTOFF", "2 PITCH", "3 PWM", "4 CHORUS"];
    let knobs = p.performance_knobs();
    core::array::from_fn(|i| {
        let (value, max) = &knobs[i];
        let control = Control::raw(labels[i], **value, *max);
        if i == 3 {
            control.with(Actuator::Dial)
        } else {
            control
        }
    })
}
