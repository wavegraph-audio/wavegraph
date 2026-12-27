#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod chrome;
mod color_scheme;
mod dial;
pub mod gesture;
pub mod layout;
mod led;
pub mod lettering;
pub mod palette;
mod path;
pub mod splash;
pub use chrome::ChromeKnob;
pub use color_scheme::{ColorPair, ColorScheme, Colorable};
pub use dial::{Dial, DialColors, dial_pointer};
pub use led::Led;
pub use path::{PathElement, PathPainter};

#[cfg(feature = "embedded-graphics")]
pub mod embedded;
#[cfg(feature = "embedded-graphics")]
pub use {embedded::Embedded, embedded_graphics};

#[cfg(all(feature = "gpui", not(target_os = "none")))]
mod gpui_painter;
#[cfg(all(feature = "gpui", not(target_os = "none")))]
pub use {gpui, gpui_painter::GpuiPainter};

#[cfg(all(feature = "vello-cpu", not(target_os = "none")))]
mod vello_painter;
#[cfg(all(feature = "vello-gpu", not(target_os = "none")))]
pub use vello_gpu;
#[cfg(all(feature = "vello-cpu", not(target_os = "none")))]
pub use {
    vello_cpu,
    vello_painter::{VelloPainter, VelloTarget, vello_color},
};

mod waveform;
pub use waveform::{TriggeredSweep, waveform_columns};

/// A position in logical panel coordinates. Positive x is right and positive y is down.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Point {
    /// Horizontal coordinate.
    pub x: i32,
    /// Vertical coordinate.
    pub y: i32,
}

impl Point {
    /// Construct a point from panel coordinates.
    #[must_use]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// A half-open rectangle, extending right and down from its origin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    /// Top-left corner.
    pub origin: Point,
    /// Horizontal extent in logical pixels.
    pub width: u32,
    /// Vertical extent in logical pixels.
    pub height: u32,
}

impl Rect {
    /// Origin plus half the extent on each axis, saturated to the coordinate range.
    #[must_use]
    pub const fn center(&self) -> Point {
        Point::new(
            self.origin.x.saturating_add_unsigned(self.width / 2),
            self.origin.y.saturating_add_unsigned(self.height / 2),
        )
    }
}

/// Draw opaque shapes in call order. The host chooses the clip region and when
/// to present the result. Clipping preserves the panel coordinate system.
pub trait Painter {
    /// Opaque color in the backend's preferred format.
    type Color: Copy;
    /// Backend drawing error.
    type Error;

    /// Fill a rectangle. An empty rectangle paints nothing.
    ///
    /// # Errors
    /// Returns the backend's drawing error.
    fn fill_rect(&mut self, bounds: Rect, color: Self::Color) -> Result<(), Self::Error>;

    /// Fill a circle inscribed in the square with this top-left corner and diameter.
    /// A zero diameter paints nothing.
    ///
    /// # Errors
    /// Returns the backend's drawing error.
    fn fill_circle(
        &mut self,
        origin: Point,
        diameter: u16,
        color: Self::Color,
    ) -> Result<(), Self::Error>;

    /// Stroke a line between the centers of two logical pixels. A zero width
    /// paints nothing. Backends choose how to rasterize the stroke edges.
    ///
    /// # Errors
    /// Returns the backend's drawing error.
    fn stroke_line(
        &mut self,
        from: Point,
        to: Point,
        width: u16,
        color: Self::Color,
    ) -> Result<(), Self::Error>;
}

/// A drawing surface with a logical extent and an opaque background fill.
pub trait Surface {
    /// Opaque color accepted by the surface.
    type Color: Copy;
    /// Error returned by the surface when drawing fails.
    type Error;

    /// The target's reported extent in its drawing coordinates. A dirty region
    /// or a backend-specific clip can restrict drawing further.
    fn bounds(&self) -> Rect;

    /// Paint the surface with a single opaque color, respecting the active clip.
    ///
    /// # Errors
    /// Returns the backend's drawing error.
    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error>;
}

/// A painter that can lend its native drawing target to the caller.
///
/// Native operations must draw in order with [`Painter`] operations on the
/// same surface and with the current clip and coordinate system. Restore any
/// native drawing state you change before resuming shared drawing.
pub trait NativePainter: Painter {
    /// The active surface. Native and shared operations use the same colors and errors.
    type Target: Surface<Color = Self::Color, Error = Self::Error> + ?Sized;

    /// Reborrow the active target for a backend-specific operation.
    fn target_mut(&mut self) -> &mut Self::Target;
}

/// A control that can draw itself with a particular painter.
pub trait Paint<P: Painter + ?Sized> {
    /// Draw the control in panel coordinates.
    ///
    /// # Errors
    /// Returns the first drawing error from the painter.
    fn paint(&self, painter: &mut P) -> Result<(), P::Error>;
}
