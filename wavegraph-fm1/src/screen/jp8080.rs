//! JP-8080 rack panel above and below the channel's full-width oscilloscope.

use super::{BAND, mixer::Band, selector::Selector, style::JP8080};
use crate::{
    envelope::EnvelopeTarget, firmware::Labels, instrument::MAX_CUTOFF_STEP, panel::Channel,
};
use fm1_graphics::Rgb565;
use fm1_graphics::embedded_graphics::{
    prelude::{Point, Size},
    text::Alignment,
};
use fm1_rticx::bsp::display::{Error, SIZE};

pub(super) const FACE: Rgb565 = JP8080.face;
pub(super) const EDGE: Rgb565 = JP8080.muted;
pub(super) const AMBER: Rgb565 = JP8080.accent;
pub(super) const PRINT: Rgb565 = JP8080.ink;
const BLACK: Rgb565 = Rgb565::new(1, 3, 4);
const RIM: Rgb565 = JP8080.surface;
const LCD: Rgb565 = Rgb565::new(12, 43, 24);

#[derive(Default)]
pub(super) struct Panel {
    status: Option<(Channel, bool, [u8; 4])>,
}

impl Panel {
    pub(super) async fn paint(
        &mut self,
        lcd: &mut super::PanelDisplay<'_>,
        pixels: &mut [[u8; 2]],
        selector: &mut Selector,
        labels: &Labels,
        entering: bool,
    ) -> Result<(), Error> {
        let ink = selector.shader();
        if entering {
            for y in (0..32).step_by(BAND) {
                let mut band = Band::new(pixels, 0, y, SIZE, 8, ink(FACE)).with_panel_type(true);
                band.label("SUPER SAW", Point::new(9, 18), Alignment::Left, ink(PRINT));
                // Use the regular font for case-sensitive chord symbols.
                band = band.with_panel_type(false);
                band.label(
                    crate::panel::Polyphony::label(labels.mode),
                    Point::new(92, 18),
                    Alignment::Center,
                    ink(AMBER),
                );
                band.rect(Point::new(0, 30), Size::new(240, 1), ink(EDGE));
                band.rect(Point::new(0, 31), Size::new(240, 1), ink(BLACK));
                lcd.write_rect(0, y, SIZE, 8, band.pixels).await?;
            }
            wordmark(pixels, ink(FACE), ink(AMBER));
            lcd.write_rect(7, 2, 100, 16, &mut pixels[..1600]).await?;
        }

        let mut key = labels.voice.note_name();
        if labels.voice.gate.note.is_none() && labels.seq.transport.playing() {
            key = if labels.seq.enabled[labels.channel.index()] {
                *b"SEQ "
            } else {
                *b"MUTE"
            };
        }
        let status = (labels.channel, labels.voice_tap, key);
        if entering || self.status != Some(status) {
            let mut display = Band::new(pixels, 0, 0, 102, 18, ink(BLACK)).with_panel_type(true);
            display.rect(Point::new(1, 1), Size::new(100, 16), ink(RIM));
            display.rect(Point::new(3, 3), Size::new(96, 12), ink(LCD));
            let left = Alignment::Left;
            display.label(
                labels.channel.short_label(),
                Point::new(7, 4),
                left,
                ink(BLACK),
            );
            display.label(
                if labels.voice_tap { "OSC" } else { "DAC" },
                Point::new(40, 4),
                left,
                ink(BLACK),
            );
            display.label(
                core::str::from_utf8(&key).expect("ASCII note name"),
                Point::new(70, 4),
                left,
                ink(BLACK),
            );
            lcd.write_rect(122, 7, 102, 18, display.pixels).await?;
            self.status = Some(status);
        }

        Ok(())
    }
}

pub(super) async fn envelope_header(
    lcd: &mut super::PanelDisplay<'_>,
    pixels: &mut [[u8; 2]],
    target: EnvelopeTarget,
    entering: bool,
) -> Result<(), Error> {
    if entering {
        wordmark(pixels, FACE, AMBER);
        lcd.write_rect(7, 2, 100, 16, &mut pixels[..1600]).await?;
        let mut band = Band::new(pixels, 0, 18, 108, 14, FACE).with_panel_type(true);
        band.label("ENVELOPES", Point::new(9, 19), Alignment::Left, PRINT);
        lcd.write_rect(0, 18, 108, 14, band.pixels).await?;
    }
    for y in [0, 16] {
        let mut band = Band::new(pixels, 110, y, 114, 16, FACE).with_panel_type(true);
        band.label("SELECT", Point::new(113, 0), Alignment::Left, PRINT);
        for (x, width, name, page) in [
            (112, 40, "AMP", EnvelopeTarget::Amp),
            (155, 66, "FILTER", EnvelopeTarget::Modulation),
        ] {
            let active = target == page;
            band.rect(
                Point::new(x, 11),
                Size::new(width, 17),
                if active { JP8080.selected.fill } else { RIM },
            );
            if !active {
                band.rect(Point::new(x + 1, 12), Size::new(width - 2, 15), FACE);
            }
            band.label(
                name,
                Point::new(x + (width / 2) as i32, 15),
                Alignment::Center,
                if active { JP8080.selected.ink } else { PRINT },
            );
        }
        lcd.write_rect(110, y, 114, 16, band.pixels).await?;
    }
    lcd.flush().await
}

fn wordmark(pixels: &mut [[u8; 2]], face: Rgb565, amber: Rgb565) {
    Band::new(pixels, 0, 0, 100, 16, face).mask(Point::zero(), super::lettering::JP, 0, [amber; 2]);
}

pub(super) fn controls(labels: &Labels) -> [super::controls::Control; 4] {
    use super::controls::{Actuator, Control, Reading};
    [
        Control::new(
            "1 CUTOFF",
            labels.voice.cutoff_step,
            MAX_CUTOFF_STEP,
            Reading::Hertz(labels.voice.cutoff_hz()),
        ),
        Control::raw("2 RESO", labels.saw.resonance, 127),
        Control::raw("3 DETUNE", labels.saw.detune, 127).with(Actuator::Dial),
        Control::raw("4 MIX", labels.saw.mix, 127).with(Actuator::Dial),
    ]
}
