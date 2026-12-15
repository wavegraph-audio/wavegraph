//! Prepare one cycle of each pluck at build time so a key strike only
//! copies numbers into the strings. No recordings or sample files are read.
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
// Keep the six recipes independent of the phrase used to audition them.
const PICKS: [(&str, [f32; 13]); 6] = [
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
];

#[allow(
    clippy::cast_precision_loss,
    clippy::arithmetic_side_effects,
    reason = "All indices are bounded by the 224-sample cycle and the 13 harmonics."
)]
fn cycle<const N: usize>(first: usize, weights: &[f32]) -> impl core::fmt::Debug {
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

    // Each group peaks below 1/4. Multiplying by 2^17 maps that
    // interval into i16, halving flash at a cost of at most 2^-18
    // per sample. Fail the build if a future pick exceeds that range.
    #[cfg(feature = "compact")]
    let samples = samples.map(|value| {
        let scaled = (value * 131_072.).round();
        assert!((f32::from(i16::MIN)..=f32::from(i16::MAX)).contains(&scaled));
        #[allow(clippy::cast_possible_truncation, reason = "Checked above.")]
        let packed = scaled as i16;
        packed
    });
    samples
}

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    let path = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo build directory"));
    let mut out = BufWriter::new(File::create(path.join("picks.rs"))?);
    for (name, a) in PICKS {
        // A longer delay spreads a cycle over more ticks. Averaging
        // neighbors then removes less treble per trip. Use more slots
        // for the upper groups so their attacks remain audible.
        writeln!(out, "static {name}: Pick = Pick {{")?;
        writeln!(out, "root: {:?},", cycle::<110>(1, &a[..1]))?;
        writeln!(out, "body: {:?},", cycle::<188>(2, &a[1..4]))?;
        writeln!(out, "edge: {:?},", cycle::<224>(5, &a[4..7]))?;
        writeln!(out, "air: {:?},", cycle::<224>(8, &a[7..]))?;
        writeln!(out, "}};")?;
    }
    out.flush()
}
