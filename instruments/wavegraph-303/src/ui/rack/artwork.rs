//! The metal cap sits inside a circular opening in the silver panel. Light from
//! the upper left catches the cap and the opposite, lower lip of the opening.

use super::RackDial;
use wavegraph_ui::{Painter, PathElement, PathPainter, Point, Rect, palette::TB303_DIAL};

/// Offset of the cap from the socket center, in full-size rack coordinates.
/// The visible flutes run down from this cap to the foot of the shaft.
const CAP: (i16, i16) = (-1, -3);

/// Metal cap and printed scale independent of the parameter binding.
/// A desktop rack chooses the size from the dial's role. A touch panel
/// can use the same full-size hardware for every rotary control.
#[derive(Clone, Copy, Debug)]
pub struct DialArt {
    center: (f32, f32),
    scale: u8,
}

impl RackDial {
    fn art(self) -> DialArt {
        DialArt {
            center: self.center,
            scale: self.scale(),
        }
    }

    /// Paint the stationary socket, fluted shaft, cap, and printed scale.
    ///
    /// # Errors
    /// Returns the first painter error.
    pub fn paint_body<P: Painter<Color = u32> + ?Sized>(
        self,
        painter: &mut P,
    ) -> Result<(), P::Error> {
        self.art().paint_body(painter, core::convert::identity)
    }

    /// Paint the index cut into the cap. A position of 0..=127 spans the
    /// travel. Fractional positions retain fine edits and frequency readback.
    ///
    /// # Errors
    /// Returns the painter error.
    pub fn paint_pointer<P: PathPainter<Color = u32> + ?Sized>(
        self,
        painter: &mut P,
        position: f32,
    ) -> Result<(), P::Error> {
        use PathElement::{Close, LineTo, MoveTo};
        let [a, b, c, d] = self.art().pointer(position);
        painter.fill_path(
            &[MoveTo(a), LineTo(b), LineTo(c), LineTo(d), Close],
            TB303_DIAL.pointer,
        )
    }
}

impl DialArt {
    /// Place a stock-size rack dial at the given center in panel pixels.
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        reason = "Panel coordinates fit in the f32 significand."
    )]
    pub fn full_size(center: Point) -> Self {
        Self {
            center: (center.x as f32, center.y as f32),
            scale: 2,
        }
    }

    /// Paint the stationary socket, fluted shaft, cap, and printed scale.
    /// Convert each opaque sRGB ink to the painter's native color.
    ///
    /// # Errors
    /// Returns the first painter error.
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "Fixed artwork coordinates are scaled by one or one half onto whole rack pixels."
    )]
    pub fn paint_body<P: Painter + ?Sized>(
        self,
        painter: &mut P,
        color: impl Fn(u32) -> P::Color,
    ) -> Result<(), P::Error> {
        let scale = u16::from(self.scale);
        let unit = f32::from(scale) * 0.5;
        let at = |x: i16, y: i16| {
            Point::new(
                micromath::F32Ext::round(self.center.0 + f32::from(x) * unit) as i32,
                micromath::F32Ext::round(self.center.1 + f32::from(y) * unit) as i32,
            )
        };
        let disc = |p: &mut P, x, y, diameter: u16, ink| {
            p.fill_circle(at(x, y), diameter * scale / 2, color(ink))
        };

        // A short cast shadow falls across the panel at four o'clock. The
        // offset floor inside the opening leaves the deepest shade at ten.
        for (x, y, diameter, color) in [
            (-5, -4, 26, 0xBEBEBF),
            (-6, -5, 26, 0xAFAFAD),
            (-8, -7, 27, 0x9B9B98),
            (-17, -17, 34, 0xF1F0EC),
            (-17, -17, 33, 0x777775),
            (-16, -16, 32, 0x333432),
            (-14, -14, 30, 0x88877F),
            (-13, -13, 28, 0xB4B1A7),
            (-12, -12, 26, 0xC7C3B9),
        ] {
            disc(painter, x, y, diameter, color)?;
        }

        // The sleeve is visible below the cap. Its grooves crowd together
        // toward the sides of the cylinder and tip toward its wider foot.
        disc(painter, -10, -9, 25, 0x98958D)?;
        disc(painter, -12, -11, 25, 0x676863)?;
        for (x, foot_x, foot_y, glint) in [
            (-11, -11, 4, 0x94968D),
            (-9, -9, 8, 0xA5A69E),
            (-6, -6, 10, 0xB7B8AE),
            (-3, -2, 12, 0xACADA3),
            (0, 1, 12, 0x9A9C92),
            (3, 4, 12, 0x898B82),
            (6, 7, 11, 0x7C7D76),
            (8, 10, 8, 0x757770),
            (10, 12, 5, 0x6D6E68),
        ] {
            painter.stroke_line(at(x - 1, 0), at(foot_x - 1, foot_y - 1), 1, color(glint))?;
            painter.stroke_line(at(x, 0), at(foot_x, foot_y), 1, color(0x3F413E))?;
        }

        // The bright rim belongs to the cap. Keep the face satin silver so
        // the black notch remains the strongest mark at every angle.
        disc(painter, CAP.0 - 11, CAP.1 - 11, 22, 0x888985)?;
        disc(painter, CAP.0 - 11, CAP.1 - 11, 21, 0xF7F6EF)?;
        disc(painter, CAP.0 - 10, CAP.1 - 10, 20, 0xC6C5BE)?;
        disc(painter, CAP.0 - 10, CAP.1 - 10, 18, 0xCCCBC5)?;
        disc(painter, CAP.0 - 9, CAP.1 - 9, 15, 0xD1D0CA)?;

        // Five graduations on each side follow the pointer's 270-degree
        // travel. The wider, square-ended noon mark identifies the midpoint.
        for (x1, y1, x2, y2) in [
            (8, -17, 10, -20),
            (15, -11, 18, -13),
            (19, -3, 22, -4),
            (18, 6, 21, 7),
            (14, 14, 16, 16),
        ] {
            for side in [-1, 1] {
                painter.stroke_line(
                    at(side * x1, y1),
                    at(side * x2, y2),
                    scale,
                    color(TB303_DIAL.tick),
                )?;
            }
        }
        painter.fill_rect(
            Rect {
                origin: at(-2, -22),
                width: 2 * u32::from(scale),
                height: 2 * u32::from(scale),
            },
            color(TB303_DIAL.tick),
        )
    }

    /// Return the four corners of the rack pointer at a continuous
    /// position in 0..=127, rounded only at the raster boundary.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Round panel coordinates to whole pixels."
    )]
    pub fn pointer_pixels(self, position: f32) -> [Point; 4] {
        self.pointer(position).map(|(x, y)| {
            Point::new(
                micromath::F32Ext::round(x) as i32,
                micromath::F32Ext::round(y) as i32,
            )
        })
    }

    fn pointer(self, position: f32) -> [(f32, f32); 4] {
        let unit = f32::from(self.scale) * 0.5;

        // Positive y points down. The tip starts at the lower left (135
        // degrees), crosses the top at half travel, and ends at lower right.
        let angle = core::f32::consts::PI * (0.75 + 1.5 * position.clamp(0.0, 127.0) / 127.0);
        let (dy, dx) = micromath::F32Ext::sin_cos(angle);

        // Rotate the four corners of the tapered index around the cap.
        // Measure its length along the radius and its width perpendicular to it.
        let point = |along, across| {
            (
                self.center.0 + unit * (f32::from(CAP.0) + along * dx - across * dy),
                self.center.1 + unit * (f32::from(CAP.1) + along * dy + across * dx),
            )
        };
        [
            point(2.3, -1.25),
            point(10.8, -1.6),
            point(10.8, 1.6),
            point(2.3, 1.25),
        ]
    }
}
