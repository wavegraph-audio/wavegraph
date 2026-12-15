//! The pluck snapshots the bend shown here. The live wheel adds to it.
use super::{
    controls::{Control, Reading},
    *,
};
use wavegraph_guitar::{Bend, parameter::TIME_STEP_MS};

pub(super) fn controls(b: Bend, envelope: bool) -> [Control; 4] {
    // The faders have 200 five-millisecond intervals. Keep the exact
    // time in the readout, including off-grid preset and remote values.
    let time = |label, ms: u16| {
        Control::new(
            label,
            (ms / u16::from(TIME_STEP_MS)) as u8,
            (1000 / u16::from(TIME_STEP_MS)) as u8,
            Reading::Time(u32::from(ms) * 1000),
        )
    };
    let back = time("4 RETURN", b.return_ms);
    if envelope {
        [
            time("1 DELAY", b.delay_ms),
            time("2 RISE", b.rise_ms),
            time("3 HOLD", b.hold_ms),
            back,
        ]
    } else {
        [
            Control::new(
                "1 DEPTH",
                (b.depth + 12) as u8,
                24,
                Reading::Semitones(b.depth),
            ),
            time("2 DELAY", b.delay_ms),
            time("3 RISE", b.rise_ms),
            back,
        ]
    }
}

impl Screen {
    pub(super) async fn paint_guitar_env(
        &mut self,
        lcd: &mut PanelDisplay<'_>,
        labels: &Labels,
    ) -> Result<(), Error> {
        const STYLE: WaveformStyle = style::waveform(&style::GUITAR);
        let bend = labels.guitar.bend;
        let page = Page::GuitarEnvelope(labels.channel, bend);
        let previous = self.page.replace(page);
        if previous == Some(page) {
            return Ok(());
        }
        if !matches!(previous, Some(Page::GuitarEnvelope(..))) {
            self.change_view(STYLE.background);
        }

        // Use the whole plot width for the gesture. Center the unbent
        // pitch between the label and faders. Scale either direction to
        // 60 px with at least a three-semitone span so a small bend stays
        // visible and a straight note never divides by zero.
        let pitch = bend.curve();
        let scale = 60. / f32::from(bend.depth.unsigned_abs().max(3));
        let trace = core::array::from_fn(|x| {
            let fraction = x as f32 / (WIDTH - 1) as f32;
            (112.5 - scale * pitch(fraction)) as u8
        });
        self.plot
            .paint(lcd, self.strip, (0, 0), STYLE, &trace)
            .await?;
        self.text.text(0, 0, b"GUITAR  BEND", STYLE.trace);
        let depth = panel_format!(20; "ALGO  {:+} st", bend.depth).expect("bend depth");
        self.text
            .text(0, 1, depth.as_bytes(), style::GUITAR.scope_peak);
        self.text.text(8, 11, labels.channel.label(), STYLE.trace);
        self.controls
            .paint(
                lcd,
                self.strip,
                self.selector,
                labels,
                &controls(bend, true),
            )
            .await?;
        self.text.paint_panel(lcd).await
    }
}
