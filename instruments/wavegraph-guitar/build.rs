//! Compile the voice and prepare each pluck as a cycle or a set of
//! oscillator starting values.
//! No recordings or sample files are read.
#[path = "build/graph.rs"]
mod graph;

#[cfg(feature = "compact")]
#[path = "src/excitation.rs"]
mod excitation;

use core::f32::consts::TAU;
use std::{
    env,
    fs::File,
    io::{self, BufWriter, Write},
    path::PathBuf,
};

// Amplitudes in thousandths of full scale, in harmonic order from 1 to 13.
// These are listening fits to the first 40 ms of a separated dance lead
// (Glass) and a keyboard performance (Nylon). The low F leans on harmonic
// two, while the upper D has more energy in harmonics three and six.
// Bass starts with a strong fundamental under the finger and enough
// fifth harmonic to carry the singing attack into the upper register.
// These are synthesized partials, independent of any recorded phrase.
const PICKS: [(&str, [f32; 13]); 7] = [
    (
        "GLASS_LOW",
        [
            104., 115., 24., 26., 36., 6., 42., 5., 30., 36., 5., 18., 32.,
        ],
    ),
    (
        "GLASS_MID",
        [150., 47., 52., 29., 27., 66., 15., 40., 43., 9., 3., 2., 0.],
    ),
    (
        "GLASS_HIGH",
        [153., 19., 77., 32., 39., 58., 8., 9., 7., 5., 4., 3., 1.],
    ),
    (
        "NYLON_LOW",
        [130., 46., 90., 43., 23., 15., 34., 6., 8., 7., 3., 4., 2.],
    ),
    (
        "NYLON_MID",
        [95., 21., 92., 46., 11., 21., 0., 16., 6., 10., 4., 5., 13.],
    ),
    (
        "NYLON_HIGH",
        [144., 104., 8., 60., 6., 20., 6., 21., 19., 14., 12., 4., 3.],
    ),
    (
        "BASS",
        [190., 44., 33., 13., 69., 15., 8., 16., 8., 15., 7., 5., 6.],
    ),
];

#[allow(
    clippy::cast_precision_loss,
    clippy::arithmetic_side_effects,
    reason = "All indices are bounded by the 224-sample cycle and the 13 harmonics."
)]
fn cycle<const N: usize, const S: usize>(first: usize, weights: &[f32]) -> String {
    // A cosine at harmonic h makes h turns in one period. Offset those
    // turns by ear to spread the initial peaks without changing the levels.
    const PHASES: [f32; 13] = [
        0., 0.61, 0.9, 0.22, 0.81, 0.36, 0.53, 0.02, 0.65, 0.12, 0.87, 0.46, 0.59,
    ];

    // The feedback average contributes half a tick to the N stored
    // samples. At tick j the string is x = j/(N+1/2) cycles into the pluck.
    let samples: [f32; N] = core::array::from_fn(|j| {
        let x = j as f32 / (N as f32 + 0.5);
        weights
            .iter()
            .enumerate()
            .map(|(i, &a)| {
                let h = first + i;
                0.001 * a * (TAU * (h as f32 * x + PHASES[h - 1])).cos()
            })
            .sum()
    });

    // A feedback average with previous-sample weight a passes squared
    // amplitude 1 - 4a(1-a) sin²(w/2) at w radians/tick. For harmonic h
    // of a loop of period P ticks, w = 2 pi h / P. Approximating sin(x)
    // by x matches losses on the two loops when 4a(1-a)/(S+a)² = 1/P²,
    // since the full string uses a = 1/2. The short string's a is about
    // 0.016, so approximate S+a by S and take the smaller quadratic root.
    let period = N as f32 + 0.5;
    let ratio = S as f32 / period;
    let weight = 0.5 * (1. - (1. - ratio * ratio).sqrt());

    // Do the polyphonic pick's resampling once, off the audio thread.
    // Equal fractions of the two periods give x/P = j/(S+a). Interpolate
    // the adjacent long-string ticks. Both approximations are least
    // accurate for the brightest partials, closest to Nyquist.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Each short loop has 0 <= x < N - 1."
    )]
    let short: [f32; S] = core::array::from_fn(|j| {
        let x = j as f32 * (period / (S as f32 + weight));
        let i = x as usize;
        samples[i] + (samples[i + 1] - samples[i]) * (x - i as f32)
    });

    // The pluck bands fit in [-1/4, 1/4). Use units of 2^-17 so the
    // error at each tick is at most 2^-18 while halving table space.
    #[cfg(feature = "compact")]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Checked before conversion."
    )]
    let short = short.map(|x| {
        let scaled = (x * 131_072.).round();
        assert!((f32::from(i16::MIN)..=f32::from(i16::MAX)).contains(&scaled));
        scaled as i16
    });

    #[cfg(feature = "compact")]
    let samples = {
        // At harmonic h the oscillator advances w = 2 pi h / (N + 1/2)
        // radians per tick. Store x[0], x[0] - x[-1], and the coefficient
        // derived in excitation::excite. No trigonometry runs at key-down.
        let partials: Vec<_> = weights
            .iter()
            .enumerate()
            .map(|(i, &a)| {
                let h = first + i;
                let w = TAU * h as f32 / (N as f32 + 0.5);
                let phase = TAU * PHASES[h - 1];
                let amplitude = 0.001 * a;
                let x = amplitude * phase.cos();
                let delta = x - amplitude * (phase - w).cos();
                [x, delta, 4. * (0.5 * w).sin().powi(2)]
            })
            .collect();

        // The old signed 16-bit tables rounded amplitudes in units of
        // 2^-17. Keep drift over this single cycle below half that step.
        let mut actual = [0.; N];
        excitation::excite(&mut actual, &partials);
        for (x, reference) in actual.into_iter().zip(samples) {
            assert!((x - reference).abs() <= 1. / 262_144.);
        }
        partials
    };
    format!("Cycle {{ full: {samples:?}, short: {short:?}, weight: {weight:?} }}")
}

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/excitation.rs");
    println!("cargo:rerun-if-changed=guitar.wg");
    let path = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo build directory"));
    let voice = graph::compile(include_str!("guitar.wg"))
        .map_err(|error| io::Error::other(format!("guitar.wg: {error}")))?;
    std::fs::write(path.join("voice.rs"), voice)?;

    let mut out = BufWriter::new(File::create(path.join("picks.rs"))?);
    for (name, a) in PICKS {
        // A longer delay spreads a cycle over more ticks. Averaging
        // neighbors then removes less treble per trip. Use more slots
        // for the upper groups so their attacks remain audible.
        writeln!(out, "static {name}: Pick = Pick {{")?;
        writeln!(out, "root: {},", cycle::<110, 28>(1, &a[..1]))?;
        writeln!(out, "body: {},", cycle::<188, 47>(2, &a[1..4]))?;
        writeln!(out, "edge: {},", cycle::<224, 56>(5, &a[4..7]))?;
        writeln!(out, "air: {},", cycle::<224, 56>(8, &a[7..]))?;
        writeln!(out, "}};")?;
    }
    out.flush()
}
