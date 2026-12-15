//! DX-style membrane legends and data-entry sliders for the two-operator voice.

use super::{BAND, mixer::Band, selector::Selector};
use crate::{
    firmware::Labels,
    panel::{Channel, Polyphony},
};
use fm1_graphics::{
    Rgb565,
    embedded_graphics::{
        prelude::{Point, Size},
        text::Alignment,
    },
};
use fm1_rticx::bsp::display::Error;
use wavegraph_fm::Patch;
use wavegraph_polysynth::VoiceMode;

pub(super) const FACE: Rgb565 = super::style::FM.face;
pub(super) const GREEN: Rgb565 = super::style::FM.accent;
pub(super) const PRINT: Rgb565 = super::style::FM.ink;
const LCD: Rgb565 = super::style::FM.scope.glass;
const INK: Rgb565 = super::style::FM.scope.trace;
// Leave the overload indicator at the right edge of the header visible.
const HEADER_WIDTH: u16 = 228;

#[derive(Default)]
pub(super) struct Panel {
    header: Option<(u8, Channel, VoiceMode, bool)>,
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
        use Alignment::{Center, Left};
        let fm = labels.fm;
        let header = (fm.program, labels.channel, labels.mode, labels.voice_tap);
        if entering || self.header != Some(header) {
            let program = panel_format!(11; "PROGRAM {:02}", u16::from(fm.program) + 1)
                .expect("one-based program number");
            for y in (0..40).step_by(BAND) {
                let mut band = Band::new(pixels, 0, y, HEADER_WIDTH, BAND as u16, FACE);
                band.title("WAVEGRAPH FM", Point::new(6, 2), PRINT);
                // Operator 2 feeds operator 1. The return above 2 is its one-sample feedback.
                band.rect(Point::new(8, 19), Size::new(16, 1), GREEN);
                band.rect(Point::new(8, 19), Size::new(1, 8), GREEN);
                band.rect(Point::new(23, 19), Size::new(1, 8), GREEN);
                band.rect(Point::new(8, 27), Size::new(68, 1), GREEN);
                for (x, number) in [(13, "2"), (46, "1")] {
                    band.rect(Point::new(x, 22), Size::new(14, 12), GREEN);
                    band.label(number, Point::new(x + 7, 23), Center, INK);
                }
                band.rect(Point::new(93, 4), Size::new(87, 31), GREEN);
                band.rect(Point::new(94, 5), Size::new(85, 29), LCD);
                band.label(&program, Point::new(99, 7), Left, INK);
                band.title(
                    Patch::PRESETS[usize::from(fm.program)].0,
                    Point::new(99, 18),
                    INK,
                );
                band.label(labels.channel.label(), Point::new(187, 3), Left, PRINT);
                band.label(
                    Polyphony::label(labels.mode),
                    Point::new(187, 15),
                    Left,
                    GREEN,
                );
                band.label(
                    if labels.voice_tap { "SRC" } else { "DAC" },
                    Point::new(187, 26),
                    Left,
                    PRINT,
                );
                band.compose(selector);
                lcd.write_rect(0, y, HEADER_WIDTH, BAND as u16, band.pixels)
                    .await?;
            }
            self.header = Some(header);
        }

        Ok(())
    }
}

pub(super) fn controls(patch: Patch) -> [super::controls::Control; 4] {
    use super::controls::{Control, Reading};
    [
        Control::new(
            "1 RATIO",
            patch.ratio as u8,
            (wavegraph_fm::Ratio::ALL.len() - 1) as u8,
            Reading::Text(patch.ratio.label()),
        ),
        Control::raw("2 INDEX", patch.index, 127),
        Control::time(
            "3 DECAY",
            patch.modulator.decay.micros(),
            &wavegraph_envelopes::adsr::TIMES_US,
        ),
        Control::raw("4 FDBK", patch.feedback, 127),
    ]
}
