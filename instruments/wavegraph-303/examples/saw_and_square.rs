//! Render the README's Saw and Square tour as mono, 48 kHz, signed 16-bit LE PCM.
//! Pass `--resonance` to hear the same three Square accents at 25% and 100%
//! resonance with overdrive bypassed. Each comparison uses a fixed gain for both takes.

use std::io::{self, Write};
use wavegraph_303::{Message, Tb303, VoiceParams, Waveform};
use wavegraph_core::sample::Sample;

const RATE: f32 = 48_000.0;
const STEP: usize = 5_760; // One sixteenth note at 125 BPM.
const GATE: usize = 3_456; // 72 ms.
const TAIL: usize = 7_680; // 160 ms.

#[derive(Clone, Copy)]
enum Step {
    Note(u8),
    Accent(u8),
    Slide(u8),
    Rest,
}

use Step::{Accent, Note, Rest, Slide};

const LINE: [Step; 16] = [
    Accent(36),
    Accent(36),
    Accent(36),
    Rest,
    Note(43),
    Slide(48),
    Note(36),
    Rest,
    Accent(36),
    Rest,
    Note(39),
    Slide(43),
    Accent(36),
    Note(48),
    Accent(46),
    Rest,
];

fn voice(shape: Waveform, resonance: f32, overdrive: f32) -> Tb303 {
    let mut voice = Tb303::new(RATE);
    voice.params = VoiceParams {
        waveform: shape,
        cutoff_hz: 160.0,
        resonance,
        accent: 1.0,
        env_oct: 0.75,
        decay_s: 0.30,
        ..VoiceParams::default()
    };
    voice.apply(Message::Overdrive(overdrive));

    // Settle the waveform switch and overdrive ramp with the gate closed.
    voice.render(&mut [0.0; 2_400]);
    voice
}

fn play(voice: &mut Tb303, steps: &[Step], sweep: bool, mut write: impl FnMut(&mut Tb303, usize)) {
    for (index, &step) in steps.iter().enumerate() {
        if sweep {
            let cutoff = match index {
                0 => Some(160.0),
                4 => Some(240.0),
                6 => Some(400.0),
                8 => Some(640.0),
                12 => Some(320.0),
                14 => Some(160.0),
                _ => None,
            };
            if let Some(hz) = cutoff {
                voice.apply(Message::CutoffHz(hz));
            }
        }

        let (note, accent, slide) = match step {
            Note(note) => (note, false, false),
            Accent(note) => (note, true, false),
            Slide(note) => (note, true, true),
            Rest => {
                write(voice, STEP);
                continue;
            }
        };
        voice.apply(Message::NoteOn {
            note,
            accent,
            slide,
        });

        // A slide starts while the preceding gate is open. Other steps
        // release before the next strike so the envelope retriggers.
        if matches!(steps.get(index.saturating_add(1)), Some(Slide(_))) {
            write(voice, STEP);
        } else {
            write(voice, GATE);
            voice.apply(Message::NoteOff(note));
            write(voice, STEP - GATE);
        }
    }
}

fn main() -> io::Result<()> {
    let mut samples = Vec::new();
    let mut render = |voice: &mut Tb303, frames| {
        let start = samples.len();
        samples.extend(core::iter::repeat_n(0.0, frames));
        voice.render(&mut samples[start..]);
    };

    if std::env::args().nth(1).as_deref() == Some("--resonance") {
        for resonance in [0.25, 1.0] {
            let mut bass = voice(Waveform::Square, resonance, 0.0);
            play(&mut bass, &LINE[..3], false, &mut render);
            render(&mut bass, TAIL);
        }
    } else {
        for shape in [Waveform::Sawtooth, Waveform::Square] {
            let mut bass = voice(shape, 1.0, 0.72).with_output_gain(0.30);
            play(&mut bass, &LINE, false, &mut render);
            play(&mut bass, &LINE, true, &mut render);
            render(&mut bass, TAIL);
        }
    }

    let mut out = io::BufWriter::new(io::stdout().lock());
    for sample in samples {
        out.write_all(&sample.to_sample::<i16>().to_le_bytes())?;
    }
    out.flush()
}
