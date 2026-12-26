//! Spectral colors shared by the overview, scrolling strips, and mesh.

use core::ops::Range;
pub(crate) use wavegraph_dj_core::band_color;
use wavegraph_media::waveform::PeakWindow;

/// Interpolate the bin colors at the center of each image pixel. The neighboring
/// bins outside a strip participate, so its edge agrees with the adjacent image.
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Coordinates are relative to the window and interpolation stays within byte endpoints."
)]
pub(crate) fn pixel_colors(
    data: &PeakWindow,
    bands: &[[u16; 3]],
    range: Range<usize>,
    total_frames: usize,
    width: usize,
    fallback: [u8; 3],
) -> Vec<[u8; 3]> {
    if bands.is_empty() || width == 0 {
        return vec![fallback; width];
    }
    let end = data.analyzed_frames.min(total_frames);
    let mut stops = (data.first_frame..end)
        .step_by(data.frames_per_peak)
        .zip(bands)
        .map(|(start, &bands)| {
            let frame = start.midpoint(start.saturating_add(data.frames_per_peak).min(end));
            let x = if frame < range.start {
                -(range.start.abs_diff(frame) as f64)
            } else {
                frame.abs_diff(range.start) as f64
            };
            (x, band_color(bands))
        });
    let Some(mut left) = stops.next() else {
        return vec![fallback; width];
    };
    let mut right = stops.next();
    let step = range.len() as f64 / width as f64;
    (0..width)
        .map(|column| {
            let x = (column as f64 + 0.5) * step;
            while let Some(next) = right
                && next.0 <= x
            {
                left = next;
                right = stops.next();
            }
            let Some((at, color)) = right else {
                return left.1;
            };
            let mix = ((x - left.0) / (at - left.0)).clamp(0., 1.);
            core::array::from_fn(|i| {
                let a = f64::from(left.1[i]);
                (a + (f64::from(color[i]) - a) * mix).round() as u8
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectral_balance_preserves_hue_across_levels() {
        let bass = band_color([100, 0, 0]);
        let hats = band_color([0, 0, 100]);
        assert!(bass[0] > bass[1] && bass[0] > bass[2]);
        assert!(hats[2] > hats[0] && hats[2] > hats[1]);
        assert_eq!(band_color([30, 60, 90]), band_color([300, 600, 900]));
    }
}
