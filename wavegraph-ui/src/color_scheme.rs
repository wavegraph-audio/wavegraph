use crate::palette::{ScopeColors, rack, scope};

/// A surface and the text or marker painted on it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ColorPair<C = u32> {
    /// Background fill.
    pub fill: C,
    /// Foreground ink.
    pub ink: C,
}

impl<C> ColorPair<C> {
    /// Pair a fill with a foreground that reads clearly on it.
    #[must_use]
    pub const fn new(fill: C, ink: C) -> Self {
        Self { fill, ink }
    }
}

/// Panel, selection and scope colors. Instruments author them in opaque
/// `0xRRGGBB` sRGB. A host can store the same roles in its native pixel format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ColorScheme<C = u32> {
    /// Main faceplate background.
    pub face: C,
    /// Inset controls and idle rows.
    pub surface: C,
    /// Primary lettering.
    pub ink: C,
    /// Secondary lettering.
    pub muted: C,
    /// Printed accents that need to read against the faceplate.
    pub accent: C,
    /// Fill and lettering for the focused control.
    pub selected: ColorPair<C>,
    /// Scope glass, grid and trace.
    pub scope: ScopeColors<C>,
    /// Zero line on the scope glass.
    pub scope_center: C,
    /// Highlight at the leading edge of a scope trace.
    pub scope_peak: C,
}

impl<C: Copy> ColorScheme<C> {
    /// Fill and lettering for an idle or selected control row.
    #[must_use]
    pub const fn row(&self, selected: bool) -> ColorPair<C> {
        if selected {
            self.selected
        } else {
            ColorPair::new(self.surface, self.ink)
        }
    }
}

impl ColorScheme {
    /// Neutral mixer and effects colors, also a starting point for new instruments.
    pub const RACK: Self = Self {
        face: rack::BACK,
        surface: rack::PLATE,
        ink: rack::TEXT,
        muted: rack::MUTED,
        accent: rack::LEVEL,
        selected: ColorPair::new(rack::LEVEL, rack::INK),
        scope: scope::MASTER,
        scope_center: rack::EDGE,
        scope_peak: rack::TEXT,
    };

    /// Neutral chassis and green phosphor scope shared by the mono and
    /// polyphonic subtractive synthesizers.
    pub const SUBTRACTIVE: Self = Self {
        scope: ScopeColors {
            glass: 0x000808,
            grid: 0x103021,
            trace: 0x4ACF5A,
        },
        scope_center: 0x215539,
        scope_peak: 0xD6FFBD,
        ..Self::RACK
    };
}

/// Supplies a panel's default colors without constructing an audio voice.
///
/// An instrument crate can expose this implementation under its `ui` feature.
/// A host can use any of the roles or override them for a particular channel.
///
/// ```rust
/// use wavegraph_ui::{ColorPair, ColorScheme, Colorable};
///
/// struct StringSynth;
///
/// impl Colorable for StringSynth {
///     const COLOR_SCHEME: ColorScheme = ColorScheme {
///         accent: 0xF4C675,
///         selected: ColorPair::new(0xF4C675, 0x171B19),
///         ..ColorScheme::RACK
///     };
/// }
///
/// fn label_ink<I: Colorable>() -> u32 {
///     I::COLOR_SCHEME.ink
/// }
///
/// assert_eq!(label_ink::<StringSynth>(), ColorScheme::RACK.ink);
/// ```
pub trait Colorable {
    /// Colors shared by presentations of this instrument.
    const COLOR_SCHEME: ColorScheme;
}
