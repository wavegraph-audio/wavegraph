//! Microwave-style edit matrix and data wheel, with an independent live frame display.

use super::{mixer::Band, selector::Selector};
use crate::{envelope::EnvelopeTarget, firmware::Labels, panel::Channel, wavetable::Program};
use fm1_graphics::Rgb565;
use fm1_graphics::embedded_graphics::{
    prelude::{Point, Size},
    text::Alignment,
};
use fm1_rticx::bsp::display::Error;
use wavegraph_wavetable::Mode;

pub(super) const FACE: Rgb565 = super::style::MICROWAVE.face;
pub(super) const RED: Rgb565 = super::style::MICROWAVE.accent;
pub(super) const PRINT: Rgb565 = super::style::MICROWAVE.ink;
const SHADOW: Rgb565 = Rgb565::new(3, 7, 7);
pub(super) const LIME: Rgb565 = Rgb565::new(20, 48, 11);
const INK: Rgb565 = Rgb565::new(2, 8, 3);

#[derive(Default)]
pub(super) struct Panel {
    bank: Option<u8>,
    frame: Option<u8>,
    status: Option<(Channel, bool, wavegraph_wavetable::VoiceMode)>,
    controls: Option<Program>,
}

impl Panel {
    pub(super) async fn paint(
        &mut self,
        lcd: &mut super::PanelDisplay<'_>,
        pixels: &mut [[u8; 2]],
        selector: &mut Selector,
        labels: &Labels,
        position: u16,
        entering: bool,
    ) -> Result<(), Error> {
        use Alignment::{Center, Left};
        let ink = selector.shader();
        let bank = labels.voice.waveform;
        let new_bank = entering || self.bank != Some(bank);
        if new_bank {
            let mut top = Band::new(pixels, 4, 0, 112, 16, ink(FACE));
            wordmark(&mut top, ink(PRINT));
            lcd.write_rect(4, 0, 112, 16, top.pixels).await?;
            let mut sub = Band::new(pixels, 4, 16, 112, 16, ink(FACE));
            sub.label(
                wavegraph_wavetable::PRESETS[usize::from(bank)].name,
                Point::new(8, 18),
                Left,
                ink(PRINT),
            );
            lcd.write_rect(4, 16, 112, 16, sub.pixels).await?;
            self.bank = Some(bank);
        }
        // The two-frame organ scan spends nearly all its time between
        // frames. Show the mix on a 0..99 scale and keep the original
        // frame number for 64-frame banks.
        let (label, frame, max) = if crate::wavetable::is_organ(bank) {
            ("MIX", ((position.min(256) * 99 + 128) / 256) as u8, 99)
        } else {
            ("FRAME", position.to_be_bytes()[0].min(63), 63)
        };
        if new_bank || self.frame != Some(frame) {
            let mut readout = Band::new(pixels, 119, 2, 68, 27, ink(FACE));
            readout.label("SCAN", Point::new(131, 4), Center, ink(PRINT));
            readout.rect(Point::new(119, 18), Size::new(26, 4), ink(SHADOW));
            readout.rect(
                Point::new(119 + i32::from(frame) * 23 / max, 17),
                Size::new(3, 6),
                ink(RED),
            );
            readout.rect(Point::new(148, 3), Size::new(38, 24), ink(SHADOW));
            readout.rect(Point::new(149, 4), Size::new(36, 22), ink(LIME));
            readout.label(label, Point::new(167, 4), Center, ink(INK));
            let digits = [b'0' + frame / 10, b'0' + frame % 10];
            readout.label(
                core::str::from_utf8(&digits).expect("digits"),
                Point::new(167, 15),
                Center,
                ink(INK),
            );
            lcd.write_rect(119, 2, 68, 27, readout.pixels).await?;
            self.frame = Some(frame);
        }
        let status = (labels.channel, labels.voice_tap, labels.mode);
        if entering || self.status != Some(status) {
            let mut side = Band::new(pixels, 188, 2, 42, 27, ink(FACE));
            side.label(
                ["1", "2", "3", "4"][labels.channel.index()],
                Point::new(193, 4),
                Center,
                ink(PRINT),
            );
            side.label(
                if labels.voice_tap { "OSC" } else { "DAC" },
                Point::new(212, 4),
                Center,
                ink(LIME),
            );
            side.label(
                crate::panel::Polyphony::label(labels.mode),
                Point::new(209, 16),
                Center,
                ink(PRINT),
            );
            lcd.write_rect(188, 2, 42, 27, side.pixels).await?;
            self.status = Some(status);
        }

        if new_bank || self.controls != Some(labels.wave) {
            let data = edit_controls(labels.wave);
            let cursor = usize::from(labels.wave.cursor);
            let moving = matches!(
                labels.wave.scan.mode,
                Mode::OneShot | Mode::PingPong | Mode::Envelope
            );
            let top = super::controls::TOP;
            lcd.paint_bands(pixels, selector, (0, top, 240, 240 - top), FACE, &|band| {
                let wheel = data[cursor];
                band.label("VALUE", Point::new(23, 196), Center, PRINT);
                band.knob(
                    Point::new(23, 221),
                    wheel.setting,
                    wheel.max,
                    [RED, SHADOW, PRINT],
                );
                for (i, control) in data.iter().enumerate() {
                    let x = 47 + (i % 2) as i32 * 95;
                    let top = 194 + (i / 2) as i32 * 22;
                    let active = i == cursor;
                    let enabled = moving || i == 0 || i == 3;
                    band.rect(
                        Point::new(x, top),
                        Size::new(91, 20),
                        if active { LIME } else { SHADOW },
                    );
                    let fg = if active {
                        INK
                    } else if enabled {
                        PRINT
                    } else {
                        super::style::MICROWAVE.muted
                    };
                    band.label(control.label, Point::new(x + 3, top), Left, fg);
                    let mut buf = heapless::String::new();
                    band.label(
                        control.reading.text(&mut buf),
                        Point::new(x + 86, top + 9),
                        Alignment::Right,
                        fg,
                    );
                    if active {
                        band.rect(Point::new(x, top), Size::new(2, 20), RED);
                    }
                }
            })
            .await?;
            self.controls = Some(labels.wave);
        }
        lcd.flush().await
    }
}

fn wordmark(band: &mut Band<'_>, ink: Rgb565) {
    const DATA: &[u8] = crate::assets::flash_asset!(
        u8,
        include_bytes!(concat!(env!("OUT_DIR"), "/wavetable.2bpp"))
    );
    const HEIGHT: u16 = 15;
    const MASK: super::lettering::Mask = super::lettering::Mask::from_packed(
        (DATA.len() * 4 / HEIGHT as usize) as u16,
        HEIGHT,
        DATA,
    )
    .expect("wordmark dimensions");
    band.mask(Point::new(8, 1), MASK, 0, [ink; 2]);
}

pub(super) async fn envelope_header(
    lcd: &mut super::PanelDisplay<'_>,
    pixels: &mut [[u8; 2]],
    target: EnvelopeTarget,
    show_mode_hint: bool,
) -> Result<(), Error> {
    use Alignment::{Center, Left};
    let position = target == EnvelopeTarget::Modulation;
    for y in [0, 8, 16, 24] {
        let mut band = Band::new(pixels, 0, y, 224, 8, FACE);
        wordmark(&mut band, PRINT);
        band.label(
            if show_mode_hint {
                "SCOPE K4 TO ENV"
            } else {
                "ENVELOPES"
            },
            Point::new(8, 18),
            Left,
            PRINT,
        );
        band.knob(
            Point::new(131, 15),
            u8::from(position),
            1,
            [RED, SHADOW, PRINT],
        );
        band.rect(Point::new(148, 2), Size::new(73, 28), SHADOW);
        band.rect(Point::new(149, 3), Size::new(71, 26), LIME);
        band.label("SELECT", Point::new(184, 4), Center, INK);
        band.label(
            if position { "POSITION" } else { "AMP" },
            Point::new(184, 17),
            Center,
            INK,
        );
        lcd.write_rect(0, y, 224, 8, band.pixels).await?;
    }
    lcd.flush().await
}

fn edit_controls(program: Program) -> [super::controls::Control; 4] {
    use super::controls::{Control, Reading};
    let s = program.scan;
    let time = if s.mode == Mode::Envelope {
        Control::time(
            "3 ATTACK",
            program.position_envelope.adsr().attack_us,
            &wavegraph_envelopes::adsr::TIMES_US[1..=34],
        )
    } else {
        Control::new(
            "3 TIME",
            s.time_index(),
            wavegraph_wavetable::Scan::LAST_TIME,
            Reading::Time(u32::from(s.travel_ms) * 1000),
        )
    };
    let mode = match s.mode {
        Mode::Stepped => "STEP",
        Mode::Smooth => "SMOOTH",
        Mode::OneShot => "ONCE",
        Mode::PingPong => "PINGPONG",
        Mode::Envelope => "ENV",
    };
    [
        Control::raw("1 START", s.start, 127),
        Control::raw("2 END", s.end, 127),
        time,
        Control::new("4 MODE", s.mode as u8, 4, Reading::Text(mode)),
    ]
}
