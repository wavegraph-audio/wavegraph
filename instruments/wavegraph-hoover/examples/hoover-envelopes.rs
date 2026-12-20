//! Hear four WaveGraph Hoover contours on A3 (220 Hz), velocity 112.
//! Render a stereo WAV from the repository root.
//!
//! ```sh
//! cargo run -p wavegraph-hoover --example hoover-envelopes --release --locked > hoover-envelopes.wav
//! ```
//!
//! Listen at 0 s for What The, 10 s for Fast Hoover, 14 s for Dominator,
//! and 18 s for Twin Peak. The first two presets differ only in timing.
//! Each of the last three plays a sixteenth at 120 BPM, then a two-second note.

use std::io::{self, BufWriter, Write};
use wavegraph_core::sample::{FromSample, I24};
use wavegraph_hoover::{Hoover, Message, Patch, Tuning};

const RATE: u32 = 48_000;
const TUNING: Tuning = Tuning::new(RATE, 1).unwrap();
const NOTE: u8 = 57;

fn strike(audio: &mut Vec<[f32; 2]>, patch: Patch, gate_ms: u32, total_ms: u32) {
    // Start each comparison with the same PWM phase, noise seed, and empty
    // chorus. Between the two strikes of one preset, only the gate changes.
    let mut synth = Hoover::new(&TUNING);
    synth.apply(Message::Patch(patch));
    synth.apply(Message::NoteOn {
        note: NOTE,
        velocity: 112,
    });

    // Each millisecond contains exactly 48 frames. Key-up starts T4 at the
    // level reached so far. Keep rendering to hear the release and chorus.
    let frames = |ms: u32| ms.checked_mul(RATE / 1000).expect("short gate or rest");
    let gate = frames(gate_ms);
    for frame in 0..frames(total_ms) {
        if frame == gate {
            synth.apply(Message::NoteOff(NOTE));
        }
        audio.push(synth.stereo_frame());
    }
}

fn main() -> io::Result<()> {
    // Give What The time to finish its slow climb. On the other presets,
    // 125 ms catches a different point on each contour. Holding for two
    // seconds reveals the shape that the short strike cuts off.
    let mut audio = Vec::new();
    strike(&mut audio, Patch::PRESETS[2].1, 6500, 10000);
    for patch in [Patch::HOOVER, Patch::DOMINATOR, Patch::PRESETS[3].1] {
        strike(&mut audio, patch, 125, 1000);
        strike(&mut audio, patch, 2000, 3000);
    }

    // One gain across both channels and all four patches preserves their
    // relative levels and stereo image. The highest sample reaches -3 dBFS.
    let peak = audio
        .iter()
        .flatten()
        .copied()
        .map(f32::abs)
        .fold(0.0, f32::max);
    assert!(peak.is_finite() && peak > 0.0);
    let gain = 10.0_f32.powf(-3.0 / 20.0) / peak;

    write_wav(io::stdout().lock(), &audio, gain)
}

fn write_wav(output: impl Write, audio: &[[f32; 2]], gain: f32) -> io::Result<()> {
    // PCM WAV uses three bytes per channel, six per stereo frame. The RIFF
    // length counts all but the first eight bytes of the 44-byte header.
    const FRAME_BYTES: u16 = 6;
    let data = u32::try_from(audio.len())
        .ok()
        .and_then(|n| n.checked_mul(u32::from(FRAME_BYTES)))
        .ok_or_else(|| io::Error::other("PCM data exceeds WAV size limit"))?;
    let riff = data
        .checked_add(36)
        .ok_or_else(|| io::Error::other("RIFF size overflow"))?;
    // The 16-byte PCM format chunk gives the decoder the channel count,
    // frames per second, bytes per second, bytes per frame, and bit depth.
    let mut out = BufWriter::new(output);
    out.write_all(b"RIFF")?;
    out.write_all(&riff.to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16_u32.to_le_bytes())?;
    out.write_all(&1_u16.to_le_bytes())?;
    out.write_all(&2_u16.to_le_bytes())?;
    out.write_all(&RATE.to_le_bytes())?;
    out.write_all(&(RATE * u32::from(FRAME_BYTES)).to_le_bytes())?;
    out.write_all(&FRAME_BYTES.to_le_bytes())?;
    out.write_all(&24_u16.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&data.to_le_bytes())?;

    // I24 occupies the low 24 bits of a signed word. Emit the first three
    // little-endian bytes, alternating left and right on each frame.
    for &sample in audio.iter().flatten() {
        let word = I24::from_sample(sample * gain).inner();
        out.write_all(&word.to_le_bytes()[..3])?;
    }
    out.flush()
}
