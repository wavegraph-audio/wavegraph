//! Performance waveforms share a time axis relative to each deck's transport.

pub(super) mod color;
#[cfg(all(feature = "waveform-mesh", any(target_os = "macos", test)))]
mod mesh;
#[cfg(all(feature = "waveform-mesh", target_os = "macos"))]
mod native;
mod strips;

use alloc::{rc::Rc, sync::Arc};
use core::{cell::RefCell, ops::Range};

use crate::audio::Pitch;
use gpui::{
    Bounds, ContentMask, Div, FontWeight, IntoElement, Pixels, Window, canvas, div, fill, point,
    prelude::*, px, relative, rgb, size,
};
use wavegraph_media::waveform::Waveform;

use super::{INK, MUTED, deck::COLORS, envelope::transient_rects};
pub(super) use strips::Detail;

const HALF_WINDOW: usize = wavegraph::SAMPLE_RATE as usize * 2;

/// Own the live display for the lifetime of the two-deck performance view.
#[derive(Default)]
pub(super) struct Stack {
    #[cfg(all(feature = "waveform-mesh", target_os = "macos"))]
    native: native::State,
}

pub(super) struct Lane {
    pub(super) waveform: Option<Arc<Waveform>>,
    pub(super) detail: Rc<RefCell<Detail>>,
    pub(super) hot_cues: [Option<usize>; 8],
    pub(super) frame: usize,
    pub(super) frames: usize,
    pub(super) first_transient: Option<usize>,
    pub(super) pitch: Pitch,
    pub(super) gain: f32,
}

impl Lane {
    fn visible(&self) -> Range<usize> {
        let half = self.pitch.source_frames(HALF_WINDOW);
        self.frame.saturating_sub(half)..self.frame.saturating_add(half).min(self.frames)
    }

    // Subtract on the frame clock before converting to pixels so the strip
    // edges and the cursor stay aligned late in a long track.
    #[allow(
        clippy::cast_precision_loss,
        reason = "Only the visible strips are projected relative to the transport."
    )]
    fn fraction(&self, frame: usize) -> f32 {
        let distance =
            frame.abs_diff(self.frame) as f32 / self.pitch.source_frames(HALF_WINDOW * 2) as f32;
        if frame >= self.frame {
            0.5 + distance
        } else {
            0.5 - distance
        }
    }

    /// Map a source image row to the lane, keeping zero amplitude centered.
    fn scaled_row(&self, row: f32) -> f32 {
        0.5 + (row - 0.5) * self.gain
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Strip edges project onto the lane's time axis."
    )]
    fn paint(&self, bounds: Bounds<Pixels>, color: u32, window: &mut Window) {
        if self.gain == 0. {
            return;
        }
        let Some(waveform) = &self.waveform else {
            return;
        };
        let Some(format) = strips::Format::new(bounds.size, window.scale_factor(), color) else {
            return;
        };
        let mut detail = self.detail.borrow_mut();
        if !detail.update(waveform, self.visible(), self.frames, format) {
            window.request_animation_frame();
        }
        let x = |frame| bounds.left() + bounds.size.width * self.fraction(frame);
        // Gain changes the strip's destination and clip together. The source
        // pixels stay at full amplitude so knob moves reuse the same images.
        let y = |row| bounds.top() + bounds.size.height * self.scaled_row(row);
        for (range, raster) in detail.images() {
            let at = Bounds::from_corners(point(x(range.start), y(0.)), point(x(range.end), y(1.)));
            // Clip the draw while keeping the full image aligned to the lane.
            let clip = Bounds::from_corners(
                point(bounds.left(), y(raster.rows.start).max(bounds.top())),
                point(bounds.right(), y(raster.rows.end).min(bounds.bottom())),
            );
            let result = window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                window.paint_image(at, at, Default::default(), raster.image.clone(), 0, false)
            });
            if let Err(err) = result {
                tracing::warn!(error = %err, "could not paint waveform strip");
            }
        }
    }
}

fn label(text: &'static str, color: u32) -> Div {
    div()
        .w(relative(0.25))
        .text_center()
        .text_color(rgb(color))
        .child(text)
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "The two lanes share one time grid."
)]
fn lane_bounds(bounds: Bounds<Pixels>, index: usize) -> Bounds<Pixels> {
    let height = bounds.size.height * 0.5;
    let top = if index == 0 {
        bounds.top()
    } else {
        bounds.top() + height
    };
    Bounds::new(point(bounds.left(), top), size(bounds.size.width, height))
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Grid geometry uses the positive canvas bounds."
)]
fn backdrop(bounds: Bounds<Pixels>, index: usize, mut rect: impl FnMut(Bounds<Pixels>, u32)) {
    rect(bounds, if index == 0 { 0x152429 } else { 0x241f1f });
    for tick in 1_u8..8 {
        let x = bounds.left() + bounds.size.width * (f32::from(tick) / 8.);
        rect(
            Bounds::new(point(x, bounds.top()), size(px(1.), bounds.size.height)),
            if tick % 2 == 0 { 0x39434a } else { 0x2c3339 },
        );
    }
    rect(
        Bounds::new(
            point(bounds.left(), bounds.center().y),
            size(bounds.size.width, px(1.)),
        ),
        0x465058,
    );
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Markers share the waveform's transport projection."
)]
fn overlay(lanes: &[Lane; 2], bounds: Bounds<Pixels>, mut rect: impl FnMut(Bounds<Pixels>, u32)) {
    for (i, lane) in lanes.iter().enumerate() {
        let area = lane_bounds(bounds, i);
        let visible = lane.visible();
        let x = |frame| area.left() + area.size.width * lane.fraction(frame);
        if let Some(frame) = lane.first_transient
            && visible.contains(&frame)
        {
            for marker in transient_rects(area, x(frame)) {
                rect(marker, wavegraph_ui::palette::rack::HOT);
            }
        }
        super::pads::marker_rects(
            area,
            lane.hot_cues,
            |at| visible.contains(&at).then(|| x(at)),
            &mut rect,
        );
    }
    rect(
        Bounds::new(
            point(bounds.center().x - px(1.), bounds.top()),
            size(px(2.), bounds.size.height),
        ),
        INK,
    );
}

impl Stack {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The two lanes divide a fixed positive canvas height."
    )]
    pub(super) fn render(
        &mut self,
        lanes: [Lane; 2],
        _window: &mut Window,
        _cx: &mut Context<super::Performance>,
    ) -> impl IntoElement + use<> {
        #[cfg(all(feature = "waveform-mesh", target_os = "macos"))]
        let native = self.native.get(_window, _cx);
        let panel = div().relative().flex_1().min_h_0();
        #[cfg(all(feature = "waveform-mesh", target_os = "macos"))]
        let panel = panel.when_some(native.as_ref(), |panel, host| {
            panel
                .child(div().absolute().inset_0().child(host.view.clone()))
                // The display has no interactive native controls. Keep window
                // shortcuts and pointer drags in GPUI when they cross the lanes.
                .child(div().absolute().inset_0().occlude())
        });
        div()
            .w_full()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .bg(rgb(0x11191f))
            .child(
                div()
                    .h(px(16.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label("−1 s", MUTED))
                    .child(label("NOW", INK))
                    .child(label("+1 s", MUTED)),
            )
            .child(
                panel
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, (), window, _| {
                                #[cfg(all(feature = "waveform-mesh", target_os = "macos"))]
                                if native
                                    .as_ref()
                                    .is_some_and(|host| host.paint(&lanes, bounds, window))
                                {
                                    return;
                                }
                                for (i, lane) in lanes.iter().enumerate() {
                                    let area = lane_bounds(bounds, i);
                                    backdrop(area, i, |rect, ink| {
                                        window.paint_quad(fill(rect, rgb(ink)))
                                    });
                                    lane.paint(area, wavegraph_dj_core::WAVEFORM_FALLBACK, window);
                                }
                                overlay(&lanes, bounds, |rect, ink| {
                                    window.paint_quad(fill(rect, rgb(ink)))
                                });
                            },
                        )
                        .size_full(),
                    )
                    .children(["A", "B"].into_iter().enumerate().map(|(i, name)| {
                        div()
                            .absolute()
                            .left(px(6.))
                            .top(relative(if i == 0 { 0. } else { 0.5 }))
                            .mt(px(3.))
                            .px_1()
                            .text_size(px(11.))
                            .font_weight(FontWeight::BOLD)
                            .bg(rgb(0x11191f))
                            .text_color(rgb(COLORS[i]))
                            .child(name)
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(frame: usize, frames: usize) -> Lane {
        Lane {
            waveform: None,
            detail: Rc::default(),
            hot_cues: [None; 8],
            frame,
            frames,
            first_transient: None,
            pitch: Pitch::default(),
            gain: 1.,
        }
    }

    #[test]
    fn a_transient_the_same_time_ahead_lines_up_on_different_length_tracks() {
        let rate = wavegraph::SAMPLE_RATE as usize;
        let a = lane(13 * rate, 30 * rate);
        let b = lane(39 * rate, 120 * rate);
        assert_eq!(a.fraction(a.frame), 0.5);
        assert_eq!(b.fraction(b.frame), 0.5);
        assert_eq!(a.fraction(a.frame + rate), 0.75);
        assert_eq!(b.fraction(b.frame + rate), 0.75);
    }

    #[test]
    fn pitched_decks_share_a_wall_clock_axis() {
        let rate = wavegraph::SAMPLE_RATE as usize;
        let mut a = lane(2 * rate, 4 * rate);
        for pitch in [Pitch::new(-800), Pitch::new(800)] {
            a.pitch = pitch;
            assert_eq!(a.fraction(a.frame + pitch.source_frames(rate)), 0.75);
        }
    }

    #[test]
    fn deck_gain_scales_the_trace_around_its_zero_line() {
        let mut lane = lane(0, 1);
        let rows = [0., 0.25, 0.5, 1.];
        assert_eq!(rows.map(|row| lane.scaled_row(row)), rows);
        lane.gain = 0.5;
        assert_eq!(
            rows.map(|row| lane.scaled_row(row)),
            [0.25, 0.375, 0.5, 0.75]
        );
        lane.gain = 0.;
        assert_eq!(rows.map(|row| lane.scaled_row(row)), [0.5; 4]);
    }

    #[test]
    fn short_tracks_keep_the_empty_space_before_start_and_after_end() {
        let rate = wavegraph::SAMPLE_RATE as usize;
        let start = lane(0, rate);
        assert_eq!(start.visible(), 0..rate);
        assert_eq!(start.fraction(0), 0.5);
        assert_eq!(start.fraction(rate), 0.75);
        let end = lane(rate, rate);
        assert_eq!(end.visible(), 0..rate);
        assert_eq!(end.fraction(0), 0.25);
        assert_eq!(end.fraction(rate), 0.5);
        assert!(lane(0, 0).visible().is_empty());
    }
}
