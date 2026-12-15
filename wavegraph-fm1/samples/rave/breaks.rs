//! Prepare the FM-1's one-bar breaks offline. See PREPARATION.md for inputs.
//! Keep the drums' internal timing, fit one bar to an exact frame count,
//! and encode only the final mono mix. The firmware does no beat slicing
//! or time stretching to follow the transport.

use std::env;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

// At 122 beats per minute a bar lasts 240/122 seconds. Using a clock
// divisible by 61 makes the duration an integer number of samples.
const HZ: usize = 10_980;
const FRAMES: usize = HZ * 240 / 122;

// Arrange each bar at 44,100 Hz and 126 BPM before changing tape speed.
// Four beats give 44,100 * 240 / 126 = 84,000 frames per bar.
const BAR: usize = 84_000;

/// Mix to mono in float so hot stereo peaks survive until the final limiter.
fn decode(path: &Path, filter: &str) -> Vec<f32> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-af", filter, "-ac", "1", "-f", "f32le", "-"])
        .output()
        .expect("run FFmpeg");
    assert!(output.status.success(), "cannot decode {}", path.display());
    let (frames, rest) = output.stdout.as_chunks::<4>();
    assert!(rest.is_empty());
    frames.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

/// Temporarily express rates in frames per bar. Resampling from the
/// source bar length to BAR changes tempo and pitch in the same ratio.
fn bar(path: &Path, frames: usize, highpass: &str) -> Vec<f32> {
    let filter = format!(
        "aformat=sample_fmts=flt,pan=mono|c0=0.5*c0+0.5*c1,{highpass}asetrate={frames},aresample={BAR},atrim=end_sample={BAR}"
    );
    let pcm = decode(path, &filter);
    assert_eq!(pcm.len(), BAR);
    pcm
}

/// Arrange a broken kick and layered backbeat against swung sixteenths.
fn two_step(pack: &Path) -> Vec<f32> {
    // Digits set the strength of each hit, from 1 to 9. The remaining
    // controls are mix gain, gate in ms, semitone shift, and offset in ms.
    let parts = [
        ("Kicks/Kick Punchy", "9.....74..8.....", 0.53, 129, 1, 0),
        ("Kicks/Kick Acoustic", "9.....65..8.....", 0.37, 73, 4, 1),
        ("Snares/Snare Tight", "....9..2....9..3", 1.00, 142, 3, 0),
        ("Claps/Clap Studio", "....8.......9...", 0.68, 127, 2, -3),
        ("Snares/Snare Rimshot", "....9....3..9...", 0.63, 103, 1, 1),
        ("Snares/Rim Side Stick", "...6...4.7.....5", 0.35, 66, 4, -1),
        (
            "Hats/Hat Closed Acoustic",
            "5.86.47.648..43.",
            0.46,
            52,
            2,
            0,
        ),
        (
            "Hats/Hat Open Electronic",
            "..7.......6...9.",
            0.30,
            127,
            -3,
            0,
        ),
        ("Percussion/Shaker", ".5.746.6.5.73.46", 0.34, 67, -1, 0),
        ("Percussion/Bongo High", ".5...3..6.....4.", 0.18, 83, 3, 3),
    ];
    let mut mix = vec![0.0_f32; BAR];
    for (name, pattern, gain, gate, shift, offset) in parts {
        // Leave ten frames before the first crossing of 3.5% of peak.
        // This keeps the attack and removes silence ahead of the strike.
        let samples = decode(
            &pack.join(format!("Drums/{name}.flac")),
            "aformat=sample_fmts=flt",
        );
        let peak = samples.iter().copied().map(f32::abs).fold(0.0, f32::max);
        let start = samples.iter().position(|x| x.abs() > 0.035 * peak).unwrap();
        let src = &samples[start.saturating_sub(10)..];

        // An octave doubles playback speed, so a shift of n semitones
        // advances 2^(n/12) input frames per output frame. Allow for
        // the last interpolation pair and cap the tail at the chosen
        // gate (44,100 / 1,000 = 441 / 10 frames per millisecond).
        let rate = 2.0_f32.powf(shift as f32 / 12.0);
        let len = (gate * 441 / 10).min(((src.len() - 1) as f32 / rate) as usize);

        // Interpolate between neighboring frames. Fade over the last
        // quarter of the gate, and scale a strength of 9 to full gain.
        let hit: Vec<_> = (0..len)
            .map(|i| {
                let pos = i as f32 * rate;
                let j = pos as usize;
                let x = src[j] + pos.fract() * (src[j + 1] - src[j]);
                let fade = (4.0 * (len - i) as f32 / len as f32).min(1.0);
                x * fade * gain / (9.0 * peak)
            })
            .collect();

        // Split each eighth 63:37. Its second sixteenth starts at
        // 2 * 0.63 = 1.26 steps. Bias by one bar before adding the
        // signed offset so early claps and long tails wrap naturally.
        assert_eq!(pattern.len(), 16);
        for (step, c) in pattern.chars().enumerate() {
            if let Some(velocity) = c.to_digit(10) {
                let grid = (BAR / 16) * (100 * step + 26 * (step % 2)) / 100;
                let at = ((BAR + grid) as i32 + offset * 441 / 10) as usize;
                for (i, x) in hit.iter().enumerate() {
                    mix[(at + i) % BAR] += x * velocity as f32;
                }
            }
        }
    }
    mix
}

/// Round off the highest peaks before reducing the sample rate. Drive
/// sets the slope near silence and the ceiling bounds the result before
/// encoding. Both are mix choices, calibrated against the compact Amen.
fn encode(output: &Path, pcm: &[f32], drive: f32, ceiling: f32) {
    let bytes: Vec<_> = pcm
        .iter()
        .flat_map(|&x| (ceiling * (drive * x).tanh()).to_le_bytes())
        .collect();

    // Fade the first three and last ten intervals, ending at frame
    // FRAMES - 1. These short ramps preserve the kick and bar length.
    let filter = format!(
        "aresample={FRAMES},afade=t=in:ss=0:ns=3,afade=t=out:ss={}:ns=10",
        FRAMES - 11
    );
    let mut child = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "f32le",
            "-ar",
            &BAR.to_string(),
            "-ac",
            "1",
            "-i",
            "-",
            "-af",
            &filter,
            "-c:a",
            "adpcm_ima_wav",
            "-block_size",
            "64",
            "-f",
            "data",
            "-map",
            "0:a",
            "-y",
        ])
        .arg(output)
        .stdin(Stdio::piped())
        .spawn()
        .expect("run FFmpeg");
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    assert!(child.wait().unwrap().success());

    // Each 64-byte block stores a predictor in the four-byte header
    // and two four-bit differences per remaining byte, or 121 frames.
    assert_eq!(
        fs::metadata(output).unwrap().len() as usize,
        FRAMES.div_ceil(121) * 64
    );
}

fn main() {
    let [sources, pack, out]: [String; 3] = env::args()
        .skip(1)
        .collect::<Vec<_>>()
        .try_into()
        .expect("breaks <Ogg directory> <Phazite pack> <output directory>");
    let (sources, pack, out) = (Path::new(&sources), Path::new(&pack), Path::new(&out));
    fs::create_dir_all(out).unwrap();

    // Keep the live drummer's pushes and ghost notes. Roll out some
    // low end to leave room for the straight kick in the house loop.
    // The kit has 170,667 frames in two bars and the house loop has
    // 170,710. Take their first halves, rounding down to whole frames.
    let live = bar(
        &sources.join("724939_8772782-hq.ogg"),
        85_333,
        "highpass=f=96,",
    );
    let house = bar(&pack.join("Loops/House 124 BPM.flac"), 85_355, "");
    let speed: Vec<_> = live
        .iter()
        .zip(house)
        .map(|(a, b)| 1.7 * a + 0.74 * b)
        .collect();
    encode(&out.join("speed.ima"), &speed, 1.27, 0.78);
    encode(&out.join("two-step.ima"), &two_step(pack), 1.6, 0.84);

    // Stop before the displaced backbeat in the second bar. This break
    // has more headroom, so bring the softer ghost notes up with drive.
    // At 113 BPM, 44,100 * 240 / 113 rounds to 93,664 frames per bar.
    let loose = bar(
        &sources.join("846944_5338633-hq.ogg"),
        93_664,
        "highpass=f=24,",
    );
    encode(&out.join("loose.ima"), &loose, 3.3, 0.85);
}
