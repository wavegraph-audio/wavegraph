use crate::HooverVoices;
use wavegraph_ui::{
    ColorPair, ColorScheme, Colorable,
    palette::{DARK_INK, ScopeColors},
};

impl<const N: usize> Colorable for HooverVoices<'_, N> {
    // MKS charcoal case, blue stripe and green LCD.
    const COLOR_SCHEME: ColorScheme = ColorScheme {
        face: 0x181821,
        surface: 0x293463,
        ink: 0xEFEBEF,
        muted: 0x5A92EF,
        accent: 0x428AF7,
        selected: ColorPair::new(0x73F3BD, DARK_INK),
        scope: ScopeColors {
            glass: 0x181821,
            grid: 0x293463,
            trace: 0x73F3BD,
        },
        scope_center: 0x428AF7,
        scope_peak: 0xC6FBD6,
    };
}
