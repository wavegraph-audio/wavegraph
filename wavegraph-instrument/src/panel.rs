//! A host places the presentation and captures input. The instrument authors its
//! geometry and converts dial travel to sound parameters.
use super::{Setting, Snapshot};
use core::convert::Infallible;
use wavegraph_ui::{
    ColorScheme, Dial, DialColors, Paint, Painter, PathElement, PathPainter, Point, Rect,
    dial_pointer, lettering::LEGEND,
};

/// Instrument artwork uses opaque RGB and logical panel coordinates.
pub type Canvas<'a> = dyn PathPainter<Color = u32, Error = Infallible> + 'a;

/// Detail level selected independently for each track.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    /// One compact strip.
    Folded,
    /// Detailed controls.
    Expanded,
}

/// A control with native values and a continuous 0..=127 pointer sweep.
#[derive(Clone, Copy, Debug)]
pub struct Control {
    /// Stable key for saving and addressing the control.
    pub id: u16,
    /// Printed panel legend.
    pub label: &'static str,
    /// Native value to pointer position.
    pub position: fn(f32) -> f32,
    /// Pointer position to native value.
    pub value: fn(f32) -> f32,
}

impl Control {
    /// Give a public parameter its panel geometry. Pointer motion can be
    /// continuous even when MIDI positions are discrete.
    #[must_use]
    pub const fn new(
        parameter: &wavegraph_core::parameter::Descriptor,
        position: fn(f32) -> f32,
        value: fn(f32) -> f32,
    ) -> Self {
        Self {
            id: parameter.id,
            label: parameter.label,
            position,
            value,
        }
    }

    /// Capture a specific instance and parameter, starting at its sounding value.
    /// The shared drag reports begin, change, end, and cancel events for this target.
    #[must_use]
    pub fn begin<E: Copy>(&self, entity: E, sound: &Snapshot, y: f32) -> Option<Capture<E>> {
        let position = (self.position)(sound.value(self.id)?).clamp(0., 127.);
        wavegraph_ui::gesture::DialDrag::begin(
            wavegraph_core::parameter::ParameterRef {
                entity,
                parameter: self.id,
            },
            position,
            y,
            self.value,
        )
    }

    /// Make a native edit from coarse or fine pointer travel.
    #[must_use]
    pub fn setting(&self, position: f32) -> Setting {
        Setting {
            id: self.id,
            value: (self.value)(position.clamp(0.0, 127.0)),
        }
    }
}

/// Pointer capture and the begin event addressed to the same instrument instance.
pub type Capture<E> = (
    wavegraph_ui::gesture::DialDrag<wavegraph_core::parameter::ParameterRef<E, u16>, f32>,
    wavegraph_ui::gesture::Edit<wavegraph_core::parameter::ParameterRef<E, u16>, f32>,
);

/// Implement this in the instrument crate for custom artwork and hit testing.
pub trait Faceplate: Sync {
    /// Logical width and height.
    fn size(&self, layout: Layout) -> (u32, u32);
    /// Paint current sounding controls without changing them.
    fn paint(&self, layout: Layout, sound: &Snapshot, target: &mut Canvas<'_>);
    /// Resolve a pointer press using the same geometry as the artwork.
    fn hit(&self, layout: Layout, point: Point) -> Option<&'static Control>;
}

/// Paint through a fallible backend and return the first drawing error to the host.
///
/// # Errors
/// Propagates the underlying painter's error.
pub fn paint<P: PathPainter<Color = u32>>(
    panel: &dyn Faceplate,
    layout: Layout,
    sound: &Snapshot,
    target: &mut P,
) -> Result<(), P::Error> {
    struct Adapter<'a, P: Painter> {
        target: &'a mut P,
        result: Result<(), P::Error>,
    }
    impl<P: Painter<Color = u32>> Painter for Adapter<'_, P> {
        type Color = u32;
        type Error = Infallible;
        fn fill_rect(&mut self, rect: Rect, color: u32) -> Result<(), Infallible> {
            if self.result.is_ok() {
                self.result = self.target.fill_rect(rect, color);
            }
            Ok(())
        }
        fn fill_circle(&mut self, p: Point, d: u16, c: u32) -> Result<(), Infallible> {
            if self.result.is_ok() {
                self.result = self.target.fill_circle(p, d, c);
            }
            Ok(())
        }
        fn stroke_line(&mut self, a: Point, b: Point, w: u16, c: u32) -> Result<(), Infallible> {
            if self.result.is_ok() {
                self.result = self.target.stroke_line(a, b, w, c);
            }
            Ok(())
        }
    }
    impl<P: PathPainter<Color = u32>> PathPainter for Adapter<'_, P> {
        fn fill_path(&mut self, path: &[PathElement], color: u32) -> Result<(), Infallible> {
            if self.result.is_ok() {
                self.result = self.target.fill_path(path, color);
            }
            Ok(())
        }
        fn stroke_path(
            &mut self,
            path: &[PathElement],
            width: f32,
            color: u32,
        ) -> Result<(), Infallible> {
            if self.result.is_ok() {
                self.result = self.target.stroke_path(path, width, color);
            }
            Ok(())
        }
    }
    let mut adapter = Adapter {
        target,
        result: Ok(()),
    };
    panel.paint(layout, sound, &mut adapter);
    adapter.result
}

/// A labeled rack face for instruments with rotary controls.
#[derive(Clone, Copy, Debug)]
pub struct DialPanel {
    /// Name printed above the controls.
    pub title: &'static str,
    /// Instrument-owned panel palette.
    pub colors: ColorScheme,
    /// Display order, shared by drawing and hit testing.
    pub controls: &'static [Control],
    /// Dials per row when expanded. Folded panels use one row.
    pub columns: u8,
}

impl DialPanel {
    fn cells(&self, layout: Layout) -> (usize, i32, i32) {
        match layout {
            Layout::Folded => (self.controls.len().max(1), 68, 38),
            Layout::Expanded => (usize::from(self.columns.max(1)), 85, 62),
        }
    }
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Logical rack coordinates are bounded by the static control layout."
    )]
    fn targets(&self, layout: Layout) -> impl Iterator<Item = (&'static Control, Point)> {
        let (columns, w, h) = self.cells(layout);
        self.controls.iter().enumerate().map(move |(i, c)| {
            let col = i32::try_from(i % columns).unwrap_or(i32::MAX);
            let row = i32::try_from(i / columns).unwrap_or(i32::MAX);
            (
                c,
                Point::new(
                    col.saturating_mul(w).saturating_add(w / 2),
                    row.saturating_mul(h).saturating_add(h / 2 + 14),
                ),
            )
        })
    }
}

/// Paint a panel legend with WaveGraph's shared lettering.
pub fn label(target: &mut Canvas<'_>, text: &str, mut p: Point, color: u32) {
    for byte in text.bytes() {
        LEGEND.glyph(byte).draw_scaled(p, 1, |rect, coverage| {
            if coverage >= 128 {
                let Ok(()) = target.fill_rect(rect, color);
            }
        });
        p.x = p.x.saturating_add(6);
    }
}

impl Faceplate for DialPanel {
    fn size(&self, layout: Layout) -> (u32, u32) {
        let (cols, w, h) = self.cells(layout);
        let rows = self.controls.len().div_ceil(cols);
        let extent = |n: usize, unit: i32| {
            u32::try_from(n)
                .unwrap_or(u32::MAX)
                .saturating_mul(unit.unsigned_abs())
        };
        (extent(cols, w), extent(rows, h).saturating_add(18))
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Only the painted pointer is rounded to one of 128 positions."
    )]
    fn paint(&self, layout: Layout, sound: &Snapshot, target: &mut Canvas<'_>) {
        let (width, height) = self.size(layout);
        let scheme = self.colors;
        let Ok(()) = target.fill_rect(
            Rect {
                origin: Point::new(0, 0),
                width,
                height,
            },
            scheme.face,
        );
        label(target, self.title, Point::new(4, 2), scheme.ink);
        let scale = if layout == Layout::Folded { 1 } else { 2 };
        for (control, center) in self.targets(layout) {
            let value = sound.value(control.id).unwrap_or_default();
            let position = (control.position)(value).clamp(0., 127.) as u8;
            let dial = Dial {
                center,
                scale,
                pointer: dial_pointer(position, 127),
                colors: DialColors {
                    shadow: scheme.muted,
                    skirt: scheme.ink,
                    bevel: scheme.muted,
                    cap: scheme.surface,
                    tick: scheme.muted,
                    pointer: scheme.accent,
                },
            };
            let Ok(()) = dial.paint(target);
            let x = center.x.saturating_sub(
                i32::try_from(control.label.len())
                    .unwrap_or(0)
                    .saturating_mul(3),
            );
            label(
                target,
                control.label,
                Point::new(
                    x,
                    center.y.saturating_add(i32::from(scale).saturating_mul(9)),
                ),
                scheme.ink,
            );
        }
    }

    fn hit(&self, layout: Layout, point: Point) -> Option<&'static Control> {
        let radius = if layout == Layout::Folded { 10 } else { 19 };
        self.targets(layout)
            .find(|(_, center)| {
                center.x.abs_diff(point.x) <= radius && center.y.abs_diff(point.y) <= radius
            })
            .map(|(control, _)| control)
    }
}
