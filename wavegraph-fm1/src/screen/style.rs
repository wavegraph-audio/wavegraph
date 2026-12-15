//! RGB565 instrument colors and FM-1 oscilloscope rendering settings.
use crate::{
    instrument::Part,
    scope::{GRID, Stripes},
};
use fm1_graphics::{Rgb565, WaveformStyle, embedded_graphics::pixelcolor::RgbColor};
use wavegraph_303::Tb303;
use wavegraph_808::Tr808;
use wavegraph_909::Tr909;
use wavegraph_fm::Fm;
use wavegraph_hoover::Hoover;
use wavegraph_monosynth::Monosynth;
use wavegraph_organ::{Organ, POLYPHONY};
use wavegraph_polysynth::Polysynth;
use wavegraph_sampler::PitchedSampler;
use wavegraph_supersaw::Supersaw;
use wavegraph_ui::{ColorPair, ColorScheme, Colorable};
use wavegraph_wavetable::Wavetable;

type Color = Rgb565;
pub(super) type RowColors = ColorPair<Color>;
pub(super) type PanelColors = ColorScheme<Color>;

pub(super) const RACK: PanelColors = ColorScheme::RACK.to_rgb565();
pub(super) const MONO: PanelColors = Monosynth::COLOR_SCHEME.to_rgb565();
const POLY: PanelColors = Polysynth::<POLYPHONY>::COLOR_SCHEME.to_rgb565();
const ORGAN: PanelColors = Organ::COLOR_SCHEME.to_rgb565();
pub(super) const TB303: PanelColors = Tb303::COLOR_SCHEME.to_rgb565();
pub(super) const TR808: PanelColors = Tr808::COLOR_SCHEME.to_rgb565();
const TR909: PanelColors = Tr909::COLOR_SCHEME.to_rgb565();
pub(super) const JP8080: PanelColors = Supersaw::COLOR_SCHEME.to_rgb565();
pub(super) const MICROWAVE: PanelColors = Wavetable::COLOR_SCHEME.to_rgb565();
pub(super) const HOOVER: PanelColors = Hoover::COLOR_SCHEME.to_rgb565();
pub(super) const GUITAR: PanelColors = crate::instrument::Lead::COLOR_SCHEME.to_rgb565();
pub(super) const FM: PanelColors = Fm::COLOR_SCHEME.to_rgb565();
pub(super) const SAMPLER: PanelColors = PitchedSampler::COLOR_SCHEME.to_rgb565();

// The three independent 303 curves share their legend inks with the sequencer.
pub(super) const ACID_LANES: [Color; 3] = [TB303.ink, TB303.accent, Color::new(1, 20, 17)];

fn mix(a: Color, b: Color) -> Color {
    Color::new(
        a.r().midpoint(b.r()),
        a.g().midpoint(b.g()),
        a.b().midpoint(b.b()),
    )
}

pub(super) const fn waveform(colors: &PanelColors) -> WaveformStyle {
    WaveformStyle {
        background: colors.scope.glass,
        grid: colors.scope.grid,
        center: colors.scope_center,
        trace: colors.scope.trace,
        grid_x: GRID,
        grid_y: GRID,
    }
}

pub(super) fn panel(colors: &PanelColors) -> WaveformStyle {
    WaveformStyle {
        background: colors.face,
        grid: colors.surface,
        center: mix(colors.surface, colors.muted),
        trace: colors.accent,
        grid_x: GRID,
        grid_y: GRID,
    }
}

#[derive(Clone, Copy)]
pub(super) struct InstrumentStyle {
    pub(super) colors: &'static PanelColors,
    pub(super) stripes: Stripes,
}

impl InstrumentStyle {
    pub(super) const RACK: Self = Self {
        colors: &RACK,
        stripes: Stripes::Normal,
    };

    pub(super) const fn for_part(part: Part) -> Self {
        let (colors, stripes) = match part {
            Part::Mono => (&MONO, Stripes::Normal),
            Part::Polysynth => (&POLY, Stripes::Normal),
            Part::Organ => (&ORGAN, Stripes::Fine),
            Part::Bass => (&TB303, Stripes::Fine),
            Part::Tr808 => (&TR808, Stripes::Wide),
            Part::Tr909 => (&TR909, Stripes::Wide),
            Part::Supersaw => (&JP8080, Stripes::Fine),
            Part::Wavetable => (&MICROWAVE, Stripes::Normal),
            Part::Hoover => (&HOOVER, Stripes::Normal),
            Part::Guitar => (&GUITAR, Stripes::Normal),
            Part::Fm => (&FM, Stripes::Normal),
            Part::Sampler => (&SAMPLER, Stripes::Normal),
        };
        Self { colors, stripes }
    }

    pub(super) fn phosphor(&self, age: usize) -> (Color, Option<Color>) {
        let colors = self.colors;
        let trace = colors.scope.trace;
        let peak = colors.scope_peak;
        match age {
            0..=3 => (peak, Some(mix(colors.scope.glass, peak))),
            4..=12 => (mix(peak, trace), None),
            _ => (trace, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_ui::{embedded::rgb565, palette::rack};

    // WCAG relative luminance, with the encoded sRGB channels normalized from RGB565.
    fn luminance(color: Color) -> f64 {
        fn linear(value: u8, max: u8) -> f64 {
            let s = f64::from(value) / f64::from(max);
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(color.r(), 31)
            + 0.7152 * linear(color.g(), 63)
            + 0.0722 * linear(color.b(), 31)
    }

    fn contrast(a: Color, b: Color) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn selectors_stand_out_on_both_row_and_panel() {
        for part in Part::ALL {
            let theme = InstrumentStyle::for_part(part).colors;
            let selected = theme.row(true);
            let normal = theme.row(false);
            for (role, a, b, minimum) in [
                ("selected vs idle fill", selected.fill, normal.fill, 4.5),
                ("selected vs panel", selected.fill, theme.face, 4.5),
                ("selected text", selected.ink, selected.fill, 7.0),
                ("idle text", normal.ink, normal.fill, 4.5),
                ("panel text", normal.ink, theme.face, 4.5),
            ] {
                let ratio = contrast(a, b);
                assert!(
                    ratio >= minimum,
                    "{part:?} {role}: {ratio:.3}:1 < {minimum}:1"
                );
            }
        }
    }

    #[test]
    fn rack_labels_and_focus_marks_stand_out_after_rgb565_conversion() {
        let selected = RACK.row(true);
        assert!(contrast(selected.fill, RACK.surface) >= 4.5);
        assert!(contrast(selected.ink, selected.fill) >= 7.0);

        for plate in [RACK.face, RACK.surface, rgb565(rack::SELECTED_PLATE)] {
            for (role, ink) in [
                ("primary", RACK.ink),
                ("secondary", RACK.muted),
                ("level and focus", RACK.accent),
                ("reverb", rgb565(rack::REVERB)),
                ("delay", rgb565(rack::DELAY)),
                ("EQ", rgb565(rack::EQ)),
                ("dynamics", rgb565(rack::DYNAMICS)),
            ] {
                let ratio = contrast(ink, plate);
                assert!(ratio >= 4.5, "{role} on {plate:?}: {ratio:.3}:1");
            }
        }
    }
}
