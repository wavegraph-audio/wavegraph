//! Regenerate the 44.1 kHz stereo codec benchmark inputs with FFmpeg 7.1.6
//! and libmp3lame. Encoder changes can alter the compressed bytes and PCM.
//!
//!    rustc --edition 2024 -O fixtures.rs
//!    ./fixtures path/to/new-directory
#![forbid(unsafe_code)]
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Feed signed, interleaved samples to FFmpeg. Keep data in the high
/// bits of each i32 so the FLAC decoder can recover the source verbatim.
/// FFmpeg encodes the top 24 bits of signed 32-bit input for 24-bit FLAC.
fn encode(source: &[i32], bits: usize, args: &[&str]) -> Vec<u8> {
    let mut child = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            if bits == 16 { "s16le" } else { "s32le" },
            "-ar",
            "44100",
            "-ac",
            "2",
            "-i",
            "pipe:0",
        ])
        .args(args)
        .arg("pipe:1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("launch ffmpeg");
    let bytes: Vec<u8> = source
        .iter()
        .flat_map(|s| {
            s.to_le_bytes()
                .into_iter()
                .skip(if bits == 16 { 2 } else { 0 })
        })
        .collect();
    child
        .stdin
        .take()
        .expect("pipe")
        .write_all(&bytes)
        .expect("write samples");
    let output = child.wait_with_output().expect("read encoder output");
    assert!(output.status.success());
    output.stdout
}

/// A fixed-seed noise source and two short chirps provide dense spectra,
/// isolated transients, and predictable low frequencies for the LPC test.
fn signal(frames: usize, kind: &str, bits: usize) -> Vec<i32> {
    let mut seed = 39_u32;
    (0..frames * 2)
        .map(|i| {
            let n = i / 2;
            // Interpret the high bit of each pseudorandom word as sign.
            // Dividing by 2^31 gives an amplitude in [-1, 1).
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = f64::from(seed.cast_signed()) / 2_147_483_648.0;

            // For frame n, use phase a*n + b*n^2 radians. Each step adds
            // a + b*(2n+1) radians, so frequency rises linearly. Choose
            // a = 0.013 on the left and 0.0173 on the right to decorrelate.
            let sweep = (n as f64 * (0.013 + (i % 2) as f64 * 0.0043 + n as f64 * 0.000001)).sin();
            let x = match kind {
                "noise" => noise * 0.9,
                "transient" if n % 987 < 24 => noise * 0.95,
                "transient" => sweep * 0.54,
                "sweep" => sweep * 0.9,
                "flac" => sweep * 0.63 + noise * 0.00036,
                _ => unreachable!(),
            };

            // Convert back to signed PCM, clearing unused low-order bits.
            (x * 2_147_483_648.0) as i32 >> (32 - bits) << (32 - bits)
        })
        .collect()
}

fn main() -> std::io::Result<()> {
    let destination = std::env::args_os().nth(1).expect("new output directory");
    let dir = Path::new(&destination);
    std::fs::create_dir(dir)?;

    // Disable tags and Xing frames. The encoder's delay and padding turn
    // the nine input PCM blocks into ten 1152-frame decoder calls.
    for (kind, rate) in [("noise", "128k"), ("transient", "192k"), ("sweep", "320k")] {
        let bytes = encode(
            &signal(1152 * 9, kind, 16),
            16,
            &[
                "-c:a",
                "libmp3lame",
                "-b:a",
                rate,
                "-id3v2_version",
                "0",
                "-write_xing",
                "0",
                "-f",
                "mp3",
            ],
        );
        std::fs::write(dir.join(format!("{kind}-{rate}.mp3")), bytes)?;
    }

    // Fix the same predictor order in both channels of each independent
    // stereo FLAC frame, including the uncommon 32-tap case.
    for (kind, order, bits) in [
        ("fixed", 0, 16),
        ("fixed", 4, 16),
        ("levinson", 8, 16),
        ("levinson", 12, 24),
        ("levinson", 32, 16),
    ] {
        let order = order.to_string();
        let bytes = encode(
            &signal(4096, "flac", bits),
            bits,
            &[
                "-c:a",
                "flac",
                "-frame_size",
                "4096",
                "-ch_mode",
                "indep",
                "-lpc_type",
                kind,
                "-min_prediction_order",
                &order,
                "-max_prediction_order",
                &order,
                "-f",
                "flac",
            ],
        );

        // A FLAC metadata block starts with flags and a 24-bit byte count.
        // Keep STREAMINFO only and set its final-block flag (RFC 9639, 8.1).
        assert_eq!(&bytes[..8], b"fLaC\0\0\0\x22");
        let mut offset = 4;
        loop {
            let [flags, a, b, c] = bytes[offset..][..4].try_into().expect("block header");
            offset += 4 + u32::from_be_bytes([0, a, b, c]) as usize;
            if flags & 128 != 0 {
                break;
            }
        }
        let mut file = bytes[..42].to_vec();
        file[4] = 128;
        file.extend_from_slice(&bytes[offset..]);
        std::fs::write(dir.join(format!("{kind}-{order}-{bits}.flac")), file)?;
    }
    Ok(())
}
