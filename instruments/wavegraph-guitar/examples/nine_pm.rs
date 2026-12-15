//! Print a four-bar loop through the live guitar, then add a stereo room.
//! Run with an optional output directory. All the notes and expressive
//! timing belong to this performance, independent of the voice algorithm.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Four bars at 126 BPM and 48 kHz fit in 24-bit frame counts. PCM levels are checked before narrowing."
)]
extern crate alloc;
use alloc::{vec, vec::Vec};
use core::f32::consts::TAU;
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
};
use wavegraph_core::{Event, Process, ProcessContext};
use wavegraph_delay::{AllpassFilter, DelayLine};
use wavegraph_guitar::{Bend, Guitar, Message, Params, Tone};

const SR: f32 = 48_000.;
const BEAT: f32 = 60. / 126.;
type Stereo = [f32; 2];

fn phrase(tone: Tone, bends: bool) -> Vec<f32> {
    let mut events = Vec::new();
    let mut play = |step: f32, note: u8, ms: u32, velocity: u8, bend: Option<Bend>| {
        // Count sixteenths from zero. The D comes a tenth of a step
        // late. At 48 frames per millisecond, start muting 42 ms before
        // the end of each note so the release fits inside its duration.
        let frame = ((step * BEAT / 4. + 0.005) * SR).round() as usize;
        let off = frame + ((ms - 42) * 48) as usize;
        let bend = bend.filter(|_| bends).unwrap_or(Params::STRAIGHT.bend);
        events.push(Event {
            frame,
            port: 0,
            message: Message::Program(Params { tone, bend }),
        });
        events.push(Event {
            frame,
            port: 0,
            message: Message::NoteOn { note, velocity },
        });
        events.push(Event {
            frame: off,
            port: 0,
            message: Message::NoteOff(note),
        });
    };

    // The first held A uses preset 001 unchanged. The other extended
    // notes reach the same interval with different wheel timings.
    let gesture = |delay_ms, rise_ms, hold_ms, return_ms| {
        Some(Bend {
            depth: 2,
            delay_ms,
            rise_ms,
            hold_ms,
            return_ms,
        })
    };
    play(2., 69, 155, 98, None);
    play(4., 69, 824, 100, Some(Params::NINE_PM.bend));
    play(12., 72, 125, 104, None);
    play(16., 72, 130, 107, None);
    play(20., 72, 310, 100, None);
    play(22.1, 74, 594, 110, gesture(156, 112, 68, 61));
    play(26., 65, 398, 112, None);
    play(34., 65, 137, 100, None);
    play(36., 67, 745, 100, gesture(215, 117, 122, 112));
    play(44., 69, 129, 103, None);
    play(48., 72, 130, 101, None);
    play(52., 72, 742, 105, gesture(220, 123, 79, 100));
    play(58., 67, 345, 100, None);

    // Stable ordering keeps the sound change before its simultaneous
    // note-on. Translate absolute frames to offsets in each audio block.
    events.sort_by_key(|e| e.frame);
    let mut guitar = Guitar::new(48_000).expect("48 kHz");
    let mut dry = vec![0.; (16. * BEAT * SR).round() as usize];
    let mut pending = events.as_mut_slice();
    for (i, block) in dry.chunks_mut(128).enumerate() {
        let start = i * 128;
        let n = pending.partition_point(|e| e.frame < start + block.len());
        let (current, rest) = pending.split_at_mut(n);
        pending = rest;
        for e in &mut *current {
            e.frame -= start;
        }
        guitar.process(&mut ProcessContext {
            frames: block.len(),
            inputs: &[],
            outputs: &mut [block],
            events: current,
            emit: &mut Err,
        });
    }
    dry
}

/// A late stereo return using damped feedback combs and allpass diffusers.
/// See Schroeder, Natural Sounding Artificial Reverberation (1962), Fig. 2.
/// Delay lengths, damping, and return levels here are listening choices.
fn room(dry: &[f32]) -> Vec<Stereo> {
    // Process a second pass to put the previous phrase's tail into the gap
    // before the first note. Each channel uses a different set of lengths.
    let n = dry.len();
    let mut out = vec![[0.; 2]; n];
    for (ch, lengths) in [
        [1559, 1663, 1811, 1951, 2063, 2281, 2557, 2707],
        [1583, 1699, 1867, 1999, 2131, 2333, 2503, 2767],
    ]
    .into_iter()
    .enumerate()
    {
        let mut wet = vec![0.; 2 * n];
        let predelay = (0.076 * SR) as usize;
        for length in lengths {
            // The amplitude after 2.55 s should be about 0.001 at low frequency.
            // A trip lasts length/SR, so raise 0.001 to that fraction of 2.55 s.
            let gain = 0.001_f32.powf(length as f32 / (2.55 * SR));
            let mut memory = vec![0.; length];
            let mut comb = DelayLine::new(&mut memory).expect("nonempty delay and stable gain");
            let mut filtered = 0.;
            for (t, y) in wet.iter_mut().skip(predelay).enumerate() {
                let back = comb.read(length);
                // Lose a little extra treble on every reflection.
                filtered += 0.5 * (back - filtered);
                comb.write(dry[t % n] + filtered * gain);
                *y += back;
            }
        }
        // Spread the reflections in time. In the first diffuser, a
        // moving tap keeps the tail from ringing at one fixed set of
        // frequencies. Use whole LFO cycles per phrase for a clean loop.
        for (stage, len) in [721, 541, 397, 173, 101, 67].into_iter().enumerate() {
            let mut storage = vec![0.; len + ch * 12];
            let mut diffuser =
                AllpassFilter::new(&mut storage, 0.65).expect("nonempty delay and stable gain");
            for (i, y) in wet.iter_mut().enumerate() {
                *y = if stage == 0 {
                    let turns = (i % n) as f32 / n as f32 * (4 + ch) as f32;
                    diffuser.tick_frac(*y, 697. + 19. * (TAU * turns).sin())
                } else {
                    diffuser.tick(*y)
                };
            }
        }
        // A small amount of tempo-related spill keeps old and new pitches
        // audible together at the turn of the bend.
        let lag = (BEAT * SR * (if ch == 0 { 0.5 } else { 0.75 })).round() as usize;
        let mut tail = 0.;
        let mut dark = 0.;
        let mut early = 0.;
        // Warm up the output filters too, so the loop boundary has the
        // same reflection history as the rest of the phrase.
        for (i, &reflection) in wet.iter().enumerate() {
            // Wrap the input against the previous phrase. The short
            // reflection widens the pick. The longer taps are darker so
            // they leave room for the next attack.
            let echo = dry[(i + n - lag) % n] + 0.6 * dry[(i + n - 2 * lag) % n];
            dark += 0.11 * (echo - dark);
            early += 0.46 * (dry[(i + n - 1063 - ch * 456) % n] - early);
            tail += 0.35 * (reflection - tail);
            if i >= n {
                out[i - n][ch] = dry[i - n] + 0.075 * early + 0.14 * dark + 0.089 * tail;
            }
        }
    }
    out
}

/// Print a standard 24-bit stereo PCM WAV, with the same gain in both
/// channels. Refuse to clip so the peak is checked on every render.
fn save(path: &Path, frames: &[Stereo], gain: f32) -> io::Result<()> {
    let rate = SR as u32;
    let bytes = frames.len() as u32 * 6;
    let mut w = BufWriter::new(File::create(path)?);
    w.write_all(b"RIFF")?;
    w.write_all(&(bytes + 36).to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16_u32.to_le_bytes())?;
    w.write_all(&[1, 0, 2, 0])?;
    w.write_all(&rate.to_le_bytes())?;
    w.write_all(&(6 * rate).to_le_bytes())?;
    w.write_all(&[6, 0, 24, 0])?;
    w.write_all(b"data")?;
    w.write_all(&bytes.to_le_bytes())?;
    let mut peak = 0_f32;
    for &v in frames.iter().flatten() {
        let x = gain * v;
        assert!(x.abs() < 1.);
        peak = peak.max(x.abs());
        w.write_all(&((x * 8388607.).round() as i32).to_le_bytes()[..3])?;
    }
    w.flush()?;
    println!("{}   peak {peak:.4}", path.display());
    Ok(())
}

fn main() -> io::Result<()> {
    let dir = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    fs::create_dir_all(&dir)?;
    let dry = phrase(Tone::Glass, true);
    let stereo = |v: &[f32]| v.iter().map(|&s| [s, s]).collect::<Vec<_>>();
    // Keep one gain for all Glass prints to isolate the room and the bend.
    save(&dir.join("WaveGraph-Guitar-9PM.wav"), &room(&dry), 1.07)?;
    save(&dir.join("WaveGraph-Guitar-Dry.wav"), &stereo(&dry), 1.07)?;
    save(
        &dir.join("WaveGraph-Guitar-Straight.wav"),
        &stereo(&phrase(Tone::Glass, false)),
        1.07,
    )?;
    save(
        &dir.join("WaveGraph-Guitar-Nylon.wav"),
        &room(&phrase(Tone::Nylon, true)),
        1.55,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_attack_before_the_wheel_moves() {
        let flat = phrase(Tone::Glass, false);
        let bent = phrase(Tone::Glass, true);
        let sample = |time: f32| (time * SR).round() as usize;
        assert_eq!(&flat[..sample(0.74)], &bent[..sample(0.74)]);
        assert_ne!(
            &flat[sample(0.85)..sample(0.96)],
            &bent[sample(0.85)..sample(0.96)]
        );
        // The next pick starts with its own history.
        assert_eq!(
            &flat[sample(1.4)..sample(1.6)],
            &bent[sample(1.4)..sample(1.6)]
        );
    }

    #[test]
    fn pick_swell_and_return_match_the_dry_reference() {
        // Measure 40 ms windows of the original 48 kHz dry synthesis
        // after undoing the WAV writer's 1.07 gain. Keep just the RMS
        // and relative brightness at each landmark, in all three registers.
        let dry = phrase(Tone::Glass, true);
        for (ms, level, brightness) in [
            (490, 0.12832, 0.21348),  // pick
            (610, 0.08819, 0.17190),  // body recedes
            (865, 0.15939, 0.08279),  // swell at full bend
            (1150, 0.08589, 0.07021), // return
            (2700, 0.10271, 0.20189), // upper D
            (3250, 0.09385, 0.13837), // low F
        ] {
            let start = ms * 48;
            let window = &dry[start..start + 40 * 48];
            let energy: f32 = window.iter().map(|x| x * x).sum();
            let rms = (energy / window.len() as f32).sqrt();

            // Differencing neighbors weights angular frequency w by
            // |1 - exp(-iw)| = 2|sin(w/2)|, emphasizing the pick. Divide
            // by the original energy before taking the root to remove gain.
            let changes: f32 = window.windows(2).map(|x| (x[1] - x[0]).powi(2)).sum();
            let ratio = (changes / energy).sqrt();

            // A 1% margin accommodates small host math differences while
            // catching changes to the tone even when tuning stays correct.
            assert!((rms / level - 1.).abs() < 0.01, "{ms} ms RMS {rms}");
            assert!(
                (ratio / brightness - 1.).abs() < 0.01,
                "{ms} ms ratio {ratio}"
            );
        }
    }

    #[test]
    fn a_pluck_can_bend_up_a_tone_and_back() {
        // Estimate pitch from the dry audio of the first long note.
        // Search in 1 Hz steps over three stable 100 ms windows.
        let samples = phrase(Tone::Glass, true);
        for (start, target) in [(0.56, 441), (0.87, 494), (1.12, 441)] {
            let k = (start * SR) as usize;
            let window = &samples[k..k + 4800];

            // Project onto sine and cosine at each frequency. The sum of
            // squares measures their combined power regardless of phase.
            let power = |hz: i32| {
                let mut re = 0.;
                let mut im = 0.;
                for (i, x) in window.iter().enumerate() {
                    let (s, c) = (TAU * hz as f32 * i as f32 / SR).sin_cos();
                    re += x * c;
                    im += x * s;
                }
                re * re + im * im
            };

            // The strongest bin should follow A4 to B4 and back to A4.
            let peak = (400..=535)
                .map(|hz| (hz, power(hz)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .expect("nonempty search range")
                .0;
            assert!(peak.abs_diff(target) <= 2);
        }
    }

    #[test]
    fn stereo_loops_fit_four_bars_and_have_headroom() {
        for (tone, gain) in [(Tone::Glass, 1.07), (Tone::Nylon, 1.55)] {
            let wet = room(&phrase(tone, true));
            assert_eq!(wet.len(), 365714);
            assert!(wet.iter().flatten().all(|x| (x * gain).abs() < 1.));
            assert!(wet.iter().any(|[l, r]| (l - r).abs() > 0.01));
        }
    }
}
