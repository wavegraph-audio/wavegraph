//! Stereo time scaling for USB decks. The needle still follows the tempo
//! fader. Every 256 DAC frames a phase vocoder stretches one window of
//! decoded PCM, then the usual fractional-delay FIR plays that stretch
//! at the requested musical pitch. B starts a block after A, so CPU1
//! has at most one stereo analysis and synthesis job per audio block.
//!
//! The source is already buffered. Analyze ahead of the needle instead
//! of delaying a locked deck relative to the other deck. During priming,
//! starvation, or a scratch the ordinary deck window is authoritative.
#![forbid(unsafe_code)]
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Ring offsets are bounded by capacity and both crossfades use Q23 samples."
)]

pub(crate) mod fft;
use crate::{controls::Settings, stream::Window};
use fft::Fft;
use fm1_audio::resample::FractionalDelay;
use wavegraph_core::sample::I24;
use wavegraph_fm1_core::OUTPUT_FRAMES;
use wavegraph_vocoder::{
    HOP, INPUT_FRAMES as SPAN, PhaseVocoder, Rates, Stage, Stereo as Pair, Workspace,
};

type Stereo = [[I24; 2]; OUTPUT_FRAMES];
const _: () = assert!(HOP == 2 * OUTPUT_FRAMES);
const _: () = assert!(FractionalDelay::CENTER == 31 && FractionalDelay::TAPS == 64);

/// The one analysis window is part of the existing audio handoff. No
/// decoder or DMA storage is shared between processors during a job.
pub(crate) struct Input {
    pcm: [Pair; SPAN],
    owner: usize,
    valid: bool,
    frame: u32,
    fraction: u16,
    rate48: bool,
}

impl Input {
    pub(crate) const fn new() -> Self {
        Self {
            pcm: [[0; 2]; SPAN],
            owner: 1,
            valid: false,
            frame: 0,
            fraction: 0,
            rate48: false,
        }
    }

    #[cfg(any(target_os = "none", test))]
    pub(crate) fn next(&mut self) {
        self.owner ^= 1;
        self.valid = false;
    }

    #[cfg(any(target_os = "none", test))]
    pub(crate) fn wants(&self, index: usize, s: Settings) -> bool {
        self.owner == index
            && s.key_lock
            && s.usb
            && s.usb_audio == crate::stream::State::Ready
            && s.playing
            && !s.hold
            && s.scrub == 0
    }

    #[cfg(any(target_os = "none", test))]
    #[allow(
        clippy::too_many_arguments,
        reason = "Snapshot the queue's occupied arc and transport coordinates together."
    )]
    pub(crate) fn capture(
        &mut self,
        ring: &[Pair],
        head: usize,
        history: usize,
        len: usize,
        eof: bool,
        frame: u32,
        fraction: i32,
        rate48: bool,
    ) {
        use wavegraph_vocoder::MARGIN;

        // A speculative window may never block a DAC request. Only a
        // known track boundary can be padded with zeros on the right.
        self.valid = eof || len >= SPAN - MARGIN;
        if !self.valid {
            return;
        }
        let back = history.min(MARGIN);
        let from = (head + ring.len() - back) % ring.len();
        let start = MARGIN - back;
        let stop = MARGIN + len.min(SPAN - MARGIN);
        let first = (stop - start).min(ring.len() - from);
        self.pcm[..start].fill([0; 2]);
        self.pcm[start..start + first].copy_from_slice(&ring[from..from + first]);
        self.pcm[start + first..stop].copy_from_slice(&ring[..stop - start - first]);
        self.pcm[stop..].fill([0; 2]);
        self.frame = frame;
        self.fraction = u16::try_from(fraction).expect("Q16 cursor fraction");
        self.rate48 = rate48;
    }
}

pub(crate) struct Buffers {
    decks: [PhaseVocoder; 2],
    rate48: [bool; 2],
    workspace: Workspace,
    timings: [u16; 4],
}

impl Buffers {
    pub(crate) const fn new() -> Self {
        Self {
            decks: [const { PhaseVocoder::new() }; 2],
            rate48: [false; 2],
            workspace: Workspace::new(),
            timings: [0; 4],
        }
    }

    fn analyze(&mut self, i: usize, input: &Input, settings: Settings, fft: &mut Fft) -> bool {
        let mut start = fm1::time::cycles();
        self.rate48[i] = input.rate48;
        let rates = Rates::from_q16(
            Settings::unity_step(input.rate48),
            settings.source_step(input.rate48),
            settings.semitones,
        )
        .expect("bounded fader, bend, sync correction, and semitones");
        let window = wavegraph_vocoder::Input {
            pcm: &input.pcm,
            frame: input.frame,
            fraction: input.fraction,
            rates,
        };
        // The 24 MHz timer advances 24 ticks per microsecond. Measure the
        // stereo hop only. FIR and mixing still count toward CPU1's peak.
        self.decks[i]
            .process_with_math::<fft::Copex, _>(&mut self.workspace, fft, window, |stage| {
                let end = fm1::time::cycles();
                let index = match stage {
                    Stage::Analysis => 0,
                    Stage::Rotation => 1,
                    Stage::Inverse => 2,
                    Stage::Synthesis => 3,
                };
                self.timings[index] =
                    u16::try_from(end.wrapping_sub(start).div_ceil(24)).unwrap_or(u16::MAX);
                start = end;
            })
            .is_ok()
    }

    fn output(&mut self, i: usize, out: &mut Stereo, blend: bool) -> bool {
        let bank = if self.rate48[i] {
            FractionalDelay::Hz48000
        } else {
            FractionalDelay::Hz44100
        };
        // Start fully wet on a steady deck. A newly primed deck keeps the
        // dry attack, then fades into the vocoder over the first 64 frames.
        let mut ramp = if blend { 0 } else { 64 };
        self.decks[i].render_with(out, |sample, pcm, phase| {
            let wet = bank.interpolate_stereo(pcm, phase);
            for side in 0..2 {
                let value = if ramp < 64 {
                    let dry = sample[side].inner();
                    dry + (((wet[side] - dry) * ramp) >> 6)
                } else {
                    wet[side]
                };
                sample[side] = I24::from_pcm_i32(value);
            }
            ramp += 1;
        }) == OUTPUT_FRAMES
    }
}

pub(crate) struct Processor {
    data: &'static mut Buffers,
    fft: Option<Fft>,
}
impl Processor {
    pub(crate) fn new(data: &'static mut Buffers, fft: Option<Fft>) -> Self {
        Self { data, fft }
    }
    pub(crate) fn reset(&mut self, i: usize) {
        self.data.decks[i].reset();
    }
    pub(crate) fn failed(&self) -> bool {
        self.fft.is_none()
    }
    pub(crate) fn active(&self) -> [bool; 2] {
        self.data.decks.each_ref().map(PhaseVocoder::ready)
    }
    pub(crate) fn take_timings(&mut self) -> [u16; 4] {
        core::mem::take(&mut self.data.timings)
    }

    pub(crate) fn render(
        &mut self,
        i: usize,
        s: Settings,
        input: &Input,
        window: &Window,
        previous: [I24; 2],
        out: &mut Stereo,
    ) {
        let selected = input.owner == i;
        let was_wet = self.data.decks[i].ready();
        // Wheel motion, reverse, pauses, and incomplete reads never
        // consume spectral history. A rim nudge still adjusts tempo.
        let forward =
            s.playing && !s.hold && s.scrub == 0 && window.active() && window.travel().is_none();
        if forward
            && s.key_lock
            && (!selected || input.valid)
            && let Some(fft) = &mut self.fft
        {
            if selected && !self.data.analyze(i, input, s, fft) {
                // A driver fault quarantines this engine. The dry path
                // uses the exact same cursor and never waits for a retry.
                self.fft = None;
            } else if self.data.decks[i].ready() {
                let blend = selected && self.data.decks[i].first_output();
                if blend {
                    window.render_prefix(&mut out[..64]);
                }
                if self.data.output(i, out, blend) {
                    return;
                }
            } else {
                window.render(out);
                return;
            }
        }
        self.data.decks[i].reset();
        window.render(out);
        if was_wet && forward {
            // The two clocks can leave dry and processed music almost
            // opposite in phase. Join at the last pre-fader value and
            // restore the dry waveform in 32 samples. Cues reset warm
            // before render, and an actual scratch must bypass at once.
            for (i, pair) in (0_i32..32).zip(out) {
                for side in 0..2 {
                    let last = previous[side].inner();
                    let delta = pair[side].inner() - last;
                    pair[side] = I24::from_pcm_i32(last + ((delta * i) >> 5));
                }
            }
        }
    }
}
