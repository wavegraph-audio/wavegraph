//! Bake the splash at build time. Opening the window needs no asset I/O or font rendering.
use ab_glyph::{Font, FontRef, ScaleFont, point};
use core::f32::consts::TAU;
extern crate alloc;
extern crate std;
use alloc::{format, vec, vec::Vec};
use std::{fs, path::Path};

const WIDTH: usize = 560;
const HEIGHT: usize = 260;
type Rgb = [u8; 3];
const PANEL: Rgb = [28, 30, 32];

/// Write 1× and 2× RLE artwork for a desktop application's build script.
///
/// # Errors
/// Returns the filesystem error if either file cannot be written.
pub fn write(out: &Path, model: &str, version: &str, status: &str) -> std::io::Result<()> {
    let version = format!("Version {version}");
    let labels = [model, &version, status];
    fs::write(
        out.join("splash.rle"),
        bake(
            1,
            include_bytes!("../../assets/splash/wordmark-414.rgba"),
            labels,
            false,
        ),
    )?;
    fs::write(
        out.join("splash-2x.rle"),
        bake(
            2,
            include_bytes!("../../assets/splash/wordmark-828.rgba"),
            labels,
            false,
        ),
    )
}

/// Rasterize the boot panel at twice the native VIBE resolution.
///
/// # Errors
/// Returns the filesystem error if the output cannot be written.
pub fn write_vibefm(out: &Path, version: &str) -> std::io::Result<()> {
    fs::write(
        out.join("vibefm.rle"),
        bake(
            2,
            include_bytes!("../../assets/splash/wordmark-828.rgba"),
            ["V I B E F M", version, "TAP TO SKIP"],
            true,
        ),
    )
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::arithmetic_side_effects,
    reason = "Pixel positions are bounded by the desktop and VIBEFM surfaces at 1x or 2x."
)]
fn bake(scale: u16, wordmark: &[u8], labels: [&str; 3], vibe: bool) -> Vec<u8> {
    let zoom = f32::from(scale);
    let scale = usize::from(scale);
    let (w, h) = if vibe { (480, 320) } else { (WIDTH, HEIGHT) };
    let (width, height) = (w * scale, h * scale);
    let mut pixels = vec![PANEL; width * height];
    let middle = if vibe { 88 } else { 67 };
    let mut last_y = middle * scale;
    let grid = 28 * scale;
    for x in 0..width {
        let t = x as f32 / width as f32;
        // The FM-1 boot scope's phase-modulated trace and second harmonic.
        let phase = TAU * (1.8 * t + 0.14 * (TAU * 3.0 * t).sin());
        let y = (zoom * (middle as f32 - 32.0 * phase.sin() - 8.0 * (2.0 * phase).sin())).round()
            as usize;
        let scope = if vibe { 176 } else { 136 };
        for row in 0..scope * scale {
            pixels[row * width + x] = if (last_y.min(y)..last_y.max(y) + scale).contains(&row) {
                [27, 124, 67]
            } else if x % grid < scale || row % grid < scale {
                [28, 49, 40]
            } else {
                [17, 30, 24]
            };
        }
        last_y = y;
    }

    let mark_width = 414 * scale;
    assert_eq!(wordmark.len(), mark_width * 72 * scale * 4);
    for (i, rgba) in wordmark.as_chunks::<4>().0.iter().enumerate() {
        let x = (if vibe { 33 } else { 24 }) * scale + i % mark_width;
        let y = (if vibe { 52 } else { 32 }) * scale + i / mark_width;
        let alpha = u16::from(rgba[3]);
        // Recolor only the green outline. Preserve neutral pixels and
        // use the original alpha coverage at every curved edge.
        let [r, g, b, _] = *rgba;
        let ink = if vibe && g > r && g > b {
            [g, g / 4, g.saturating_sub(g / 4)]
        } else {
            [r, g, b]
        };
        for (bg, fg) in pixels[y * width + x].iter_mut().zip(ink) {
            *bg = ((u16::from(*bg) * (255 - alpha) + u16::from(fg) * alpha + 127) / 255) as u8;
        }
    }

    let face = FontRef::try_from_slice(epaint_default_fonts::UBUNTU_LIGHT).expect("bundled font");
    let mut label = |text: &str, x: f32, baseline: f32, size: f32, ink: Rgb| {
        let font = face.as_scaled(size * zoom);
        let mut pos = point(x * zoom, baseline * zoom);
        if vibe {
            let advance: f32 = text.chars().map(|c| font.h_advance(font.glyph_id(c))).sum();
            pos.x = (width as f32 - advance) * 0.5;
        }
        for c in text.chars() {
            let mut glyph = font.scaled_glyph(c);
            glyph.position = pos;
            pos.x += font.h_advance(glyph.id);
            if let Some(shape) = face.outline_glyph(glyph) {
                let bounds = shape.px_bounds();
                shape.draw(|dx, dy, a| {
                    let x = bounds.min.x as usize + dx as usize;
                    let y = bounds.min.y as usize + dy as usize;
                    if x < width && y < height {
                        let pixel = &mut pixels[y * width + x];
                        *pixel = core::array::from_fn(|i| {
                            (f32::from(pixel[i]) * (1.0 - a) + f32::from(ink[i]) * a) as u8
                        });
                    }
                });
            }
        }
    };
    if vibe {
        label(labels[0], 0., 236., 64., [255, 80, 185]);
        label(labels[1], 0., 266., 21., [212, 222, 223]);
        label(labels[2], 0., 301., 16., [249, 143, 200]);
    } else {
        label(labels[0], 23., 202., 62., [0, 255, 60]);
        label(labels[1], 26., 235., 19., [198, 202, 201]);
        label(labels[2], 423., 235., 19., [198, 202, 201]);
    }
    // The device uses exactly two source pixels per axis. Average each
    // 2 by 2 footprint before quantizing to the display's RGB565 format.
    // Both dimensions shrink together, including the original 828 by 144 mark.
    let (width, height, pixels) = if vibe {
        let mut native = Vec::with_capacity(w * h);
        for row in pixels.chunks_exact(2 * width) {
            for x in (0..width).step_by(2) {
                native.push(core::array::from_fn(|i| {
                    let sum = [x, x + 1, x + width, x + width + 1]
                        .into_iter()
                        .map(|j| u16::from(row[j][i]))
                        .sum::<u16>();
                    u8::try_from((sum + 2) / 4).expect("mean of four bytes")
                }));
            }
        }
        (w, h, native)
    } else {
        (width, height, pixels)
    };
    // The flat colors form long runs. Store dimensions, then (length, RGB)
    // so the first paint only has to fill spans of native screen pixels.
    let mut packed = Vec::new();
    for dimension in [width, height] {
        packed.extend_from_slice(
            &u16::try_from(dimension)
                .expect("splash dimension")
                .to_le_bytes(),
        );
    }
    for run in pixels.chunk_by(|a, b| a == b) {
        for chunk in run.chunks(usize::from(u16::MAX)) {
            packed.extend_from_slice(
                &u16::try_from(chunk.len())
                    .expect("bounded run")
                    .to_le_bytes(),
            );
            packed.extend_from_slice(&chunk[0]);
        }
    }
    packed
}
