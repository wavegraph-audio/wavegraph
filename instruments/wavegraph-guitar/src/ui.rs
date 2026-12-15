use crate::GuitarVoices;
use wavegraph_ui::{
    ColorPair, ColorScheme, Colorable,
    palette::{DARK_INK, ScopeColors},
};

impl<const N: usize, const R: usize, const B: usize, const H: usize> Colorable
    for GuitarVoices<N, R, B, H>
{
    // Midnight blue body, seafoam dials, and an amber selection lamp.
    const COLOR_SCHEME: ColorScheme = ColorScheme {
        face: 0x112939,
        surface: 0x20536A,
        ink: 0xF2FCFA,
        muted: 0x98BFCA,
        accent: 0x50E3C2,
        selected: ColorPair::new(0xFFD66E, DARK_INK),
        scope: ScopeColors {
            glass: 0x08202C,
            grid: 0x194354,
            trace: 0x50E3C2,
        },
        scope_center: 0x386377,
        scope_peak: 0xFFD66E,
    };
}
