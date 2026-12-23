//! Compile the per-key graph and bake two single-cycle frames per organ.
//!
//! Every oscillator in the original WaveGraph House voice shares one phase.
//! Its sustained mixture B and key pulse P therefore repeat once per root
//! cycle. Interpolating from B + P to B gives B + (1 - t)P, the original
//! linear percussion decay. The voice still plays its own amplitude envelope.
//! Compact builds also encode all four banks for direct reads from flash.

use core::f64::consts::{PI, TAU};
use std::{env, fs, path::PathBuf};

#[path = "build/graph.rs"]
mod graph;
mod pack;

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=pack.rs");
    println!("cargo:rerun-if-changed=build/graph.rs");
    println!("cargo:rerun-if-changed=wavetable.wg");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let voice = graph::compile(include_str!("wavetable.wg"))
        .map_err(|error| std::io::Error::other(format!("wavetable.wg: {error}")))?;
    fs::write(out.join("voice.rs"), voice)?;

    let house = bank(false);
    let analog = bank(true);
    fs::write(out.join("house.wt12"), &house)?;
    fs::write(out.join("analog.wt12"), &analog)?;
    if env::var_os("CARGO_FEATURE_COMPACT").is_some() {
        fs::write(out.join("house.wtd"), pack::bank(&house))?;
        fs::write(out.join("analog.wtd"), pack::bank(&analog))?;
        for name in ["reso-saw", "vocal-formants"] {
            let source = format!("banks/{name}.wt12");
            println!("cargo:rerun-if-changed={source}");
            fs::write(
                out.join(format!("{name}.wtd")),
                pack::bank(&fs::read(source)?),
            )?;
        }
    }
    Ok(())
}

/// Evaluate a cycle at phase `x` in radians. Each pitch range retains at most
/// `limit` harmonics of the root so the player can stay below Nyquist.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Harmonics are positive and at most 63."
)]
fn sample(x: f64, limit: u32, percussion: f64, analog: bool) -> f64 {
    // The original triangle starts at -1. Its slope alternates between
    // +/-2/pi. Integrating the square wave's odd sine series (4/pi)/n
    // gives the triangle's cosine coefficients -8/(pi*n)^2, with no DC.
    // For a waveform at k times the root, retain terms with k*n <= limit.
    let triangle = |k: u32| {
        (1..=limit / k)
            .step_by(2)
            .map(|n| {
                let n = f64::from(n);
                -8.0 * (n * f64::from(k) * x).cos() / (PI * n).powi(2)
            })
            .sum::<f64>()
    };

    // A unit rising saw from -1 to +1 has sine coefficient -2/(pi*n)
    // by integration by parts. Subtracting the half-cycle shifted saw
    // from the original and reversing polarity gives +4/(pi*n) on odd
    // terms and cancels all even ones, the positive-first square.
    let sine = |n: u32| {
        if n <= limit {
            (f64::from(n) * x).sin()
        } else {
            0.0
        }
    };
    let square = |k: u32| {
        (1..=limit / k)
            .step_by(2)
            .map(|n| 4.0 * sine(n * k) / (PI * f64::from(n)))
            .sum::<f64>()
    };

    // Retain the FM-1 Deep House mix. Analog layers a 3:1 triangle/saw
    // with a triangle two octaves up and a square three octaves up. House
    // uses a triangle and two sines. Tone scales only the highest layer.
    let (low, mid, high) = if analog {
        let saw = (1..=limit)
            .map(|n| -2.0 * sine(n) / (PI * f64::from(n)))
            .sum::<f64>();
        ((3.0 * triangle(1) + saw) / 4.0, triangle(4), square(8))
    } else {
        (triangle(1), sine(3), sine(6))
    };
    let body = (18.0 * low + 8.0 * mid + 7.0 * (90.0 / 127.0) * high) / 32.0;

    // The square key pulse starts positive at 16x. Only its first and
    // third partials can fit under the highest table limit (63). The
    // original Q15 pulse times Q15 gain shifts by 18, leaving gain / 8.
    let click = square(16) * (percussion / 128.0) / 8.0;

    // Match the old level of 28 across both frames. At effective velocity
    // v, the old gain was (28/128) * (v/128). The player applies (1/4) *
    // (v/127) after the touch curve, so bake their ratio into the cycles.
    (body + click) * (28.0 / 32.0) * (127.0 / 128.0)
}

/// Pack the six pitch ranges in `wavegraph_wavetable::Bank` order.
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "Each table has an even, nonzero length. Quantized samples fit 12 bits."
)]
fn bank(analog: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    for percussion in [0.0, 127.0] {
        for (points, limit) in [(256, 63), (128, 31), (64, 15), (32, 7), (32, 3), (32, 1)] {
            // Sample one turn without repeating its endpoint. Each signed
            // sample occupies twelve low bits of the little-endian pair.
            let pcm = |i: u32| {
                let phase = TAU * f64::from(i) / f64::from(points);
                let q = (sample(phase, limit, percussion, analog) * 2048.0).round();
                assert!((-2048.0..=2047.0).contains(&q));
                (q as i32) & 0xfff
            };
            for i in (0..points).step_by(2) {
                let pair = pcm(i) | (pcm(i + 1) << 12);
                bytes.extend_from_slice(&pair.to_le_bytes()[..3]);
            }
        }
    }
    bytes
}
