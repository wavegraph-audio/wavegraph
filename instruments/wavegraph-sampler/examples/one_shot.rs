//! Render a PCM clip through a WaveGraph patch and write s16le to stdout.

use std::{
    env, fs,
    io::{self, Write},
};
use wavegraph_core::sample::{I24, Sample};
use wavegraph_dsp::{Event, Process, bytecode::Program, dsp::Software};
#[cfg(feature = "stereo")]
use wavegraph_sampler::StereoSampler;
use wavegraph_sampler::{Message, Sampler};

const BLOCK_FRAMES: usize = 128;

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let mut path = || {
        args.next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "pass an s16le file"))
    };
    let input = path()?;
    if input == "--stereo" {
        #[cfg(feature = "stereo")]
        {
            let pcm = fs::read(path()?)?;
            let mut voice = StereoSampler::from_pcm16le(&pcm).ok_or_else(incomplete_frame)?;
            return render::<2>(&mut voice, pcm.len() / 4);
        }
        #[cfg(not(feature = "stereo"))]
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "enable the stereo crate feature to play stereo PCM",
        ));
    }
    let pcm = fs::read(input)?;
    let mut voice = Sampler::from_pcm16le(&pcm).ok_or_else(incomplete_frame)?;
    render::<1>(&mut voice, pcm.len() / 2)
}

fn incomplete_frame() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "incomplete PCM16 frame")
}

fn render<const CHANNELS: usize>(
    voice: &mut dyn Process<Message, I24>,
    frames: usize,
) -> io::Result<()> {
    let graph_error = |error| io::Error::other(format!("one-shot patch: {error:?}"));
    // Call object 0 with no signal inputs and one output per channel.
    let code = [
        wavegraph_core::bytecode::VERSION,
        1,
        0,
        0,
        u8::try_from(CHANNELS).map_err(io::Error::other)?,
    ];
    let program = Program::<1, CHANNELS>::decode(&code).map_err(graph_error)?;
    let mut objects = [voice];
    let mut patch = program.bind(&mut objects).map_err(graph_error)?;
    let mut buses = [[I24::default(); BLOCK_FRAMES]; CHANNELS];
    let trigger = [Event {
        frame: 0,
        port: 0,
        message: Message::Trigger,
    }];
    let mut events = trigger.as_slice();
    let mut out = io::BufWriter::new(io::stdout().lock());
    for start in (0..frames).step_by(BLOCK_FRAMES) {
        patch
            .render(&mut Software, &mut buses, &[events], |_, event| Err(event))
            .map_err(graph_error)?;
        let count = frames.saturating_sub(start).min(BLOCK_FRAMES);
        for i in 0..count {
            for bus in &buses {
                out.write_all(&bus[i].to_sample::<i16>().to_le_bytes())?;
            }
        }
        events = &[];
    }
    out.flush()
}
