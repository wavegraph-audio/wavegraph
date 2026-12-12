//! Faceplate legends and colors for the same voice identities used by MIDI
//! and the dry stems. Deriving lane metadata from `Voice::ALL` keeps the
//! sequencer's rows in signal-outlet order.

use crate::Tr808;
use wavegraph_ui::{
    ColorPair, ColorScheme, Colorable,
    palette::{TR808, drums, rack, scope},
};

impl Colorable for Tr808 {
    const COLOR_SCHEME: ColorScheme = ColorScheme {
        face: TR808.body,
        surface: TR808.keys[0],
        ink: TR808.ink,
        muted: TR808.legend,
        accent: TR808.accent,
        selected: ColorPair::new(TR808.accent, rack::INK),
        scope: scope::TR808,
        scope_center: 0x635131,
        scope_peak: drums::STRIKE_808,
    };
}

impl crate::Voice {
    /// Molded switch color for this voice on the charcoal kit.
    #[must_use]
    pub const fn key_color(self) -> u32 {
        use wavegraph_ui::palette::TR808_KEYS;

        match self {
            Self::Kick => TR808_KEYS[0],
            Self::Snare | Self::ClosedHat => TR808_KEYS[1],
            Self::OpenHat | Self::Clap => TR808_KEYS[2],
            Self::Cowbell => TR808_KEYS[3],
        }
    }
}
