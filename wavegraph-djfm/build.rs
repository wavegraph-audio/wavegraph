//! Cut two one-minute DJ records from a small bank of original beats.
//!
//! A beat lasts 60/128 s. Storing 12,288 samples per beat gives a source
//! rate of 26,214.4 Hz and direct access in either direction, even in
//! the middle of a scratch. Render the instruments at twice that
//! rate, then low-pass, decimate, and compand before measuring the peaks.
//! The recording, the scroll, and the overview share one arrangement.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Offline synthesis uses floating-point signals, fixed beat lengths, and bounded table indices."
)]

use core::f32::consts::PI;
use std::{env, fs, io, path::PathBuf};
use wavegraph_303::{Message, Tb303, VoiceParams, Waveform};
use wavegraph_808::{Tr808, Voice};
use wavegraph_909::{BassDrum, HandClap};
use wavegraph_voices::{SineOperator, Tuning};

const BANK_FRAMES: u16 = 12288;
const SAMPLES: usize = BANK_FRAMES as usize;
const BEAT: usize = 2 * SAMPLES;
const STEP: usize = BEAT / 4;
const CLOCK: u32 = 2 * BANK_FRAMES as u32 * 128;
const RATE: f32 = 2. * BANK_FRAMES as f32 * 128. / 60.;

// Each row is a bar. Both sides start with a kick, then make room for
// each other. A drops the kick in bars 13-16, B in bars 21-24. The last
// four bars thin out for mixing back into the opening bar.
#[rustfmt::skip]
const SILVER_BOX: [[u8; 4]; 32] = [
    [ 2, 1, 0, 3], [ 2, 1, 4, 1], [ 2, 3, 0, 1], [ 2, 3, 4,16],
    [ 2, 3, 4, 5], [ 2, 3, 4, 1], [ 2, 3, 6, 5], [ 2, 7, 8,17],
    [ 6, 7, 8, 9], [ 6, 7, 4, 5], [ 6, 7, 8, 9], [ 6, 7,16,17],
    [14,15,14,15], [14,15,14,16], [14,15,14,15], [14,15,16,17],
    [10,11,12,13], [10,11, 8, 9], [10,11,12,13], [10,11,12,17],
    [ 6, 7, 8, 9], [10,11,12,13], [ 6, 7, 8, 9], [10,11,16,17],
    [10, 3,12, 5], [ 6,11, 8,13], [ 2, 7, 4, 9], [ 2, 3, 4,16],
    [ 2, 3, 0, 1], [ 2, 1, 0, 5], [ 0, 1, 0, 1], [ 0, 1, 0,17],
];

#[rustfmt::skip]
const NIGHT_SHIFT: [[u8; 4]; 32] = [
    [ 2, 1, 4, 1], [ 0, 3, 0, 5], [ 2, 1, 4, 1], [ 2, 3, 0,16],
    [ 2, 3, 4, 5], [ 2, 1, 4, 3], [ 2, 3, 4, 5], [ 0, 3,16,17],
    [ 6, 7, 8, 9], [ 2, 7, 4, 5], [ 6, 7, 8, 9], [ 0, 3, 0,17],
    [10,11,12,13], [10, 3,12, 5], [10,11,12,13], [10,11,12,17],
    [ 6, 7, 8, 9], [ 6, 3, 8, 5], [ 6, 7, 8, 9], [ 6, 7,16,17],
    [14,15,14,15], [14,15,14,16], [14,15,14,15], [14,15,16,17],
    [10,11,12,13], [ 2, 3, 4, 5], [ 6, 7, 8, 9], [10,11,12,17],
    [ 2, 1, 4, 1], [ 0, 3, 0, 5], [ 0, 1, 4, 1], [ 0, 1,16,17],
];

/// Silver Box moves a C minor pentatonic line through three filter registers.
/// Each step is a MIDI key, a rest (0), or a slide target (negative key).
fn acid(beat: usize, out: &mut [f32]) {
    let line: [i8; 4] = match beat {
        2 | 6 | 10 => [36, 0, 36, -48],
        3 | 7 | 11 => [0, 43, 39, 36],
        4 | 8 | 12 => [36, -46, 0, 43],
        5 | 9 | 13 => [39, 36, 0, 34],
        14 => [48, 0, 55, -58],
        15 => [0, 51, 48, 0],
        16 => [48, -60, 55, 51],
        _ => return,
    };

    // The higher register swaps the saw for the hollow square wave.
    // Let the overdrive and shape ramps settle before opening the gate.
    let mut synth = Tb303::new(RATE).with_output_gain(0.36);
    synth.params = VoiceParams {
        waveform: if beat >= 10 {
            Waveform::Square
        } else {
            Waveform::Sawtooth
        },
        cutoff_hz: match beat {
            2..=5 => 150.,
            6..=9 => 340.,
            _ => 560.,
        },
        resonance: 0.86,
        accent: 0.92,
        env_oct: 1.6,
        decay_s: 0.23,
        ..VoiceParams::default()
    };
    synth.apply(Message::Overdrive(0.42));
    synth.render(&mut [0.; 2048]);

    // Keep the preceding gate high into a slide. Otherwise release
    // after 5/8 of a step, leaving the 303 to play out its own tail.
    for (i, step) in out.as_chunks_mut::<STEP>().0.iter_mut().enumerate() {
        let note = line[i].unsigned_abs();
        if note == 0 {
            synth.render(step);
            continue;
        }
        synth.apply(Message::NoteOn {
            note,
            accent: i == 0 || i == 3,
            slide: line[i] < 0,
        });
        if line.get(i + 1).is_some_and(|&key| key < 0) {
            synth.render(step);
        } else {
            let (gate, release) = step.split_at_mut(5 * STEP / 8);
            synth.render(gate);
            synth.apply(Message::NoteOff(note));
            synth.render(release);
        }
    }
}

/// Night Shift answers the acid line with offbeat organ chords. Each
/// voicing uses four equal-tempered keys, voiced from the bottom up.
#[allow(
    clippy::cast_precision_loss,
    reason = "Q15 sine outputs fit exactly in f32."
)]
fn organ(beat: usize, out: &mut [f32]) {
    let (notes, steps) = match beat {
        2 | 10 => ([48, 67, 70, 75], 0b0010),
        3 | 11 => ([51, 70, 75, 79], 0b0101),
        4 | 12 => ([43, 67, 70, 77], 0b1001),
        5 | 13 => ([46, 65, 72, 74], 0b0100),
        6 => ([48, 63, 67, 70], 0b0100),
        7 => ([46, 65, 72, 74], 0b0011),
        8 => ([51, 67, 70, 75], 0b0100),
        9 => ([43, 65, 70, 74], 0b0110),
        14 => ([55, 70, 75, 79], 0b1000),
        15 => ([53, 70, 74, 77], 0b0010),
        16 => ([48, 67, 70, 75], 0b1011),
        _ => return,
    };

    // Each bit opens a gate, most significant first. Delay the second
    // and fourth sixteenths by 1/10 step for a 55:45 swing ratio.
    let tuning = Tuning::new(CLOCK, 60).expect("positive sample rate");
    for i in 0..4 {
        if steps & (8 >> i) == 0 {
            continue;
        }
        let start = STEP * i + (i % 2) * STEP / 10;
        let mut gain = if beat >= 10 { 0.29 } else { 0.25 };
        let mut voices = [SineOperator::ZERO; 4];
        let mut harmonics = [SineOperator::ZERO; 4];

        // Add a bright third harmonic that fades faster than the
        // fundamental. Its 21 ms time constant models the percussive
        // attack, while the lower partials ring out up to 190 ms.
        let mut bright = 0.7;
        let attack_decay = (-1.0 / (RATE * 0.021)).exp();
        let decay = (-1.0 / (RATE * if beat == 14 { 0.19 } else { 0.076 })).exp();
        for sample in &mut out[start..] {
            for (j, &key) in notes.iter().enumerate() {
                let step = tuning.phase_step(key);
                let tone = voices[j].tick(step, 0);
                let overtone = harmonics[j].tick(step * 3, 0);
                let weight = if j == 0 { 1.25 } else { 1.1 };
                *sample += weight * gain * (tone as f32 + bright * overtone as f32) / 32768.;
            }
            bright *= attack_decay;
            gain *= decay;
        }
    }
}

/// Strike the kits once and reuse their dry stems at several levels.
/// A 909 anchors A. The softer 808 on B leaves room for kicks on A.
struct Drums {
    kick: Vec<f32>,
    clap: Vec<f32>,
    closed: Vec<f32>,
    open: Vec<f32>,
    snare: Vec<f32>,
    bell: Vec<f32>,
}

impl Drums {
    fn new(side_b: bool) -> Self {
        let mut kit = Tr808::new(CLOCK, 60).expect("positive rate");
        kit.send(wavegraph_808::Message::Controls(wavegraph_808::Controls {
            kick_decay: 12,
            ..wavegraph_808::Controls::INITIAL
        }));
        let mut kick = BassDrum::new(CLOCK, 60).expect("positive rate");
        let mut clap = HandClap::new(CLOCK, 60).expect("positive rate");
        for voice in Voice::ALL {
            if voice == Voice::OpenHat {
                continue;
            }
            kit.trigger(voice, 115);
        }
        kick.trigger();
        clap.trigger();

        // The two hats choke each other on the same kit, so sample
        // the open hat on a second instance with its full decay.
        let mut hat = Tr808::new(CLOCK, 60).expect("positive rate");
        hat.trigger(Voice::OpenHat, 115);
        let mut stems: [Vec<f32>; 6] = core::array::from_fn(|_| Vec::with_capacity(BEAT));
        for _ in 0..BEAT {
            let mut frame = kit.next_voices();
            frame[3] = hat.next_voices()[3];
            if !side_b {
                frame[0] = kick.next_frame();
                frame[4] = clap.next_frame();
            }
            for (stem, value) in stems.iter_mut().zip(frame) {
                stem.push(f32::from(value));
            }
        }
        // Peak-normalized hits let the score specify gains directly.
        for stem in &mut stems {
            let peak = stem.iter().fold(0.0_f32, |a, x| a.max(x.abs()));
            assert!(peak > 0.);
            for sample in stem {
                *sample /= peak;
            }
        }
        let [kick, snare, closed, open, clap, bell] = stems;
        Self {
            kick,
            clap,
            closed,
            open,
            snare,
            bell,
        }
    }

    fn play(&self, side_b: bool, beat: usize, out: &mut [f32]) {
        let mut hit = |stem: &[f32], step: usize, gain: f32| {
            for (sample, x) in out[step * STEP..].iter_mut().zip(stem) {
                *sample += x * gain;
            }
        };

        // A is four on the floor. B drops the backbeat kicks in its
        // second phrase and slips in a pickup kick before the next bar.
        if beat < 14 && !(side_b && (beat == 7 || beat == 9)) {
            hit(&self.kick, 0, if side_b { 0.80 } else { 0.89 });
        }
        if side_b && (beat == 8 || beat == 12) {
            hit(&self.kick, 3, 0.54);
        }
        if beat % 2 == 1 {
            hit(&self.clap, 0, 0.52);
        }
        hit(&self.closed, if side_b { 1 } else { 0 }, 0.26);
        hit(&self.open, 2, if side_b { 0.33 } else { 0.45 });
        if beat >= 6 {
            hit(&self.closed, 3, 0.22);
        }

        // Alternating cowbell and snare pickups punctuate the fourth
        // bars. A snare roll cues the return of the full kick pattern.
        if side_b && (beat == 5 || beat == 9 || beat == 16) {
            hit(&self.bell, 1, 0.22);
        }
        if beat == 13 || beat == 16 {
            hit(&self.snare, 3, 0.36);
        }
        if beat == 17 {
            for (step, gain) in [0.33, 0.45, 0.57, 0.69].into_iter().enumerate() {
                hit(&self.snare, step, gain);
            }
        }
    }
}

/// Low-pass below the bank's Nyquist limit, then keep every second frame.
/// A symmetric 61-point Hann-windowed sinc puts the cutoff 10% below
/// the new Nyquist limit. Centering the kernel keeps strikes on grid.
#[allow(
    clippy::cast_precision_loss,
    reason = "The fade ramps span at most 158 samples."
)]
fn cut(audio: &[f32]) -> Vec<f32> {
    // In units of the original Nyquist frequency the cutoff is 0.9/2.
    // The ideal low-pass kernel sin(pi*f*n)/(pi*n) has limit f at n=0.
    // Taper both ends and divide by the sum of the taps for unity DC gain.
    let cutoff = 0.9 / 2.;
    let kernel: Vec<f32> = (-30_i16..=30)
        .map(|n| {
            if n == 0 {
                return cutoff;
            }
            let t = PI * f32::from(n);
            (cutoff * t).sin() / t * (0.5 + 0.5 * (t / 30.).cos())
        })
        .collect();
    let dc: f32 = kernel.iter().sum();

    // Start each beat at zero and bring the last sample back to zero.
    // The short attack preserves kick clicks. The longer release fades
    // any ringing voices without knowing which beat follows this one.
    (0..SAMPLES)
        .map(|i| {
            let center = 2 * i;
            let value: f32 = kernel
                .iter()
                .enumerate()
                .filter_map(|(j, &k)| audio.get((center + j).checked_sub(30)?).map(|&x| k * x))
                .sum();
            let attack = i.min(15) as f32 / 15.;
            let release = (SAMPLES - 1 - i).min(158) as f32 / 158.;
            0.89 * (1.55 * value / dc).tanh() * attack * release
        })
        .collect()
}

/// Store each sample as a signed square root biased by 128. Squaring
/// the distance from 128 in the decoder gives quieter hats and tails
/// much finer resolution than a linear eight-bit recording would.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Samples are bounded by the output saturator to +/-0.89."
)]
fn encode(x: f32) -> u8 {
    (128. + 127. * x.abs().sqrt().copysign(x)).round() as u8
}

fn decode(code: u8) -> i16 {
    let x = i32::from(code) - 128;
    let sample = x * x.abs() * 32_767 / (127 * 127);
    i16::try_from(sample.max(-32_767)).expect("PCM16")
}

/// One row represents 1/32 of a beat. Feed the decoded samples to the
/// two crossovers from wavegraph-media's waveform/spectrum.rs at the
/// bank rate. Peak widths and band colors both describe the stored audio.
fn analyze(samples: &[u8], peaks: &mut Vec<u8>) {
    // Use trapezoidal poles because the upper crossover is much closer
    // to Nyquist at this rate. For the analog pole dy/dt = 2*pi*f*(x-y),
    // a half step g = tan(pi*f/Fs) prewarps the crossover. Solving
    // y = state + g*(x-y) gives the coefficient g/(1+g). The other
    // half step stores 2*y-state, so alternating inputs reach the high
    // band without a residual low-pass component at Nyquist.
    let alpha = [220., 2500.].map(|hz| {
        let g = (PI * hz / (RATE / 2.)).tan();
        g / (1. + g)
    });
    let [mut low, mut wide] = [0.0; 2];
    for row in samples.as_chunks::<384>().0 {
        let mut min = 0_i16;
        let mut max = 0_i16;
        let mut sums = [0.; 3];
        for &code in row {
            let sample = decode(code);
            min = min.min(sample);
            max = max.max(sample);
            let x = f32::from(sample);
            let bass = low + alpha[0] * (x - low);
            let body = wide + alpha[1] * (x - wide);
            low = 2. * bass - low;
            wide = 2. * body - wide;
            sums[0] += bass.abs();
            sums[1] += (body - bass).abs();
            sums[2] += (x - body).abs();
        }

        // Emphasize the dominant band for the small LCD. The three
        // endpoints are WaveGraph DJ's warm red, green, and ice blue.
        let [bass, mid, high] = sums.map(|x| x.powi(3));
        let total = (bass + mid + high).max(1.);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "Convex blend of RGB bytes."
        )]
        let blend =
            |r: f32, g: f32, b: f32| ((bass * r + mid * g + high * b) / total).round() as u16;
        let rgb = ((blend(206., 69., 149.) >> 3) << 11)
            | ((blend(65., 207., 218.) >> 2) << 5)
            | (blend(75., 113., 255.) >> 3);
        let magnitude = |x: i16| u8::try_from(x.unsigned_abs() >> 7).expect("15-bit magnitude");
        peaks.extend([magnitude(min), magnitude(max)]);
        peaks.extend(rgb.to_le_bytes());
    }
}

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo build directory"));
    let mut beats = Vec::new();
    let mut sequence = Vec::new();
    let mut peaks = Vec::new();
    for (side_b, bars) in [(false, SILVER_BOX), (true, NIGHT_SHIFT)] {
        let drums = Drums::new(side_b);
        let base = u8::try_from(beats.len() / SAMPLES).map_err(io::Error::other)?;
        for index in bars.into_iter().flatten() {
            assert!(index < 18);
            sequence.push(base + index);
        }
        for beat in 0..18 {
            let mut audio = vec![0.; BEAT];
            if side_b {
                organ(beat, &mut audio);
            } else {
                acid(beat, &mut audio);
            }
            drums.play(side_b, beat, &mut audio);
            let encoded: Vec<_> = cut(&audio).into_iter().map(encode).collect();
            assert_eq!((encoded[0], encoded[SAMPLES - 1]), (128, 128));
            analyze(&encoded, &mut peaks);
            beats.extend(encoded);
        }
    }
    let lut: Vec<_> = (0..=255)
        .flat_map(|code| decode(code).to_le_bytes())
        .collect();
    fs::write(out.join("sequence.bin"), sequence)?;
    fs::write(out.join("peaks.bin"), peaks)?;
    fs::write(out.join("lut.bin"), lut)?;
    fs::write(out.join("beats.bin"), beats)
}
