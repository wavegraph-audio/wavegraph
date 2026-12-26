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
    reason = "Bounded 1024-frame transforms, Q16 steps, and local offsets. Absolute cursors are subtracted in i64."
)]

pub(crate) mod fft;
mod phase;
use crate::{controls::Settings, stream::Window};
use fft::Fft;
use fm1_audio::resample::FractionalDelay;
use phase::{Phases, Workspace};
use wavegraph_core::sample::I24;
use wavegraph_fm1_core::OUTPUT_FRAMES;

const N: usize = 1024;
const HOP: usize = 2 * OUTPUT_FRAMES;
const _: () = assert!(HOP == N / 4);
const HALF: usize = N / 2;
const BINS: usize = HALF + 1;
type Pair = [i16; 2];
type Stereo = [[I24; 2]; OUTPUT_FRAMES];

// T is the transport multiplier in [0.88,1.12] and P is musical pitch
// in [2^(-2/12),2^(2/12)]. An edge in this window can need at most
// N * max(|T/P - 1|, |P/T - 1|) < 283 frames of adjustment. Include
// 32 earlier frames for the FIR and round the margin up to 320.
const MARGIN: usize = 320;
const PAD: usize = 32;
const SPAN: usize = N + 2 * MARGIN;
const _: () = assert!(PAD > FractionalDelay::CENTER);

// At most ceil(256 * 48000 / 44117.6 * 2^(2/12)) = 313 source samples
// in a hop. Keep the paired MAC kernel's full guard on both sides.
const PCM: usize = 384;
const _: () = assert!(PCM > 313 + 2 * PAD);

/// The one analysis window is part of the existing audio handoff. No
/// decoder or DMA storage is shared between processors during a job.
pub(crate) struct Input {
    pcm: [Pair; SPAN],
    owner: usize,
    valid: bool,
    frame: u32,
    fraction: i32,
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
        // A speculative window may never block a DAC request. Only a
        // known track boundary can be padded with zeros on the right.
        self.valid = eof || len >= N + MARGIN;
        if !self.valid {
            return;
        }
        let back = history.min(MARGIN);
        let from = (head + ring.len() - back) % ring.len();
        let start = MARGIN - back;
        let stop = MARGIN + len.min(N + MARGIN);
        let first = (stop - start).min(ring.len() - from);
        self.pcm[..start].fill([0; 2]);
        self.pcm[start..start + first].copy_from_slice(&ring[from..from + first]);
        self.pcm[start + first..stop].copy_from_slice(&ring[..stop - start - first]);
        self.pcm[stop..].fill([0; 2]);
        self.frame = frame;
        self.fraction = fraction;
        self.rate48 = rate48;
    }
}

struct Deck {
    phases: Phases,
    scan: phase::Scan,
    // The inverse produces a window at the source rate. Keep the
    // unfinished contributions in float until the last overlap.
    tail: [[f32; 2]; N],
    frame: u32,
    start: i32,
    hops: [usize; 4],
    warm: u8,
    residue: i32,
    phase: i32,
    step: i32,
    rate48: bool,
}

impl Deck {
    const fn new() -> Self {
        Self {
            phases: Phases::new(),
            scan: phase::Scan::EMPTY,
            tail: [[0.; 2]; N],
            frame: 0,
            start: 0,
            hops: [0; 4],
            warm: 0,
            residue: 0,
            phase: 0,
            step: 0,
            rate48: false,
        }
    }

    fn reset(&mut self) {
        // The next analysis overwrites every old bin and tail sample.
        self.warm = 0;
        self.scan = phase::Scan::EMPTY;
        self.residue = 0;
        self.hops = [0; 4];
    }

    fn analyze(
        &mut self,
        input: &Input,
        settings: Settings,
        work: &mut Workspace,
        fft: &mut Fft,
    ) -> bool {
        let begin = fm1::time::cycles();
        // The final FIR advances by P * source_rate / DAC_rate in Q16.
        // P = 2^(semitones/12). Keep the low bits when the 256-frame
        // boundary is between samples so semitones never drift in time.
        let pitch = match settings.semitones {
            -2 => 0.890_898_7_f32,
            -1 => 0.943_874_3,
            1 => 1.059_463_1,
            2 => 1.122_462,
            _ => 1.0,
        };
        self.rate48 = input.rate48;
        let unity = if self.rate48 { 71303 } else { 65510 };
        let source = (unity * i32::from(settings.motor_rate()) + 500) / 1000;
        self.step = rounded(pitch * if self.rate48 { 71303.0 } else { 65510.0 });
        let (mut offset, mut attack) = self.scan.align(input, source, self.step, self.residue);
        let delta = i64::from(input.frame) - i64::from(self.frame) + i64::from(offset - self.start);
        // A jump unrelated to normal forward progress cannot contribute
        // a valid phase observation or a usable preceding overlap.
        if self.warm != 0 && !(1..512).contains(&delta) {
            self.reset();
            (offset, attack) = self.scan.align(input, source, self.step, 0);
        }
        self.start = offset;
        self.frame = input.frame;

        let at = usize::try_from(320 + offset).expect("bounded window");
        let src = &input.pcm[at..at + N];
        if !work.forward(src, fft) {
            return false;
        }
        let analyzed = fm1::time::cycles();
        let last = self.hops[0];
        let advance = if self.warm == 0 {
            None
        } else {
            Some(i16::try_from(delta).expect("one hop"))
        };
        self.phases.lock(work, advance, last, attack);
        let rotated = fm1::time::cycles();
        if !work.inverse(fft) {
            return false;
        }
        let inverted = fm1::time::cycles();
        self.synthesize(work, last);
        // The 24 MHz peripheral timer advances 24 ticks per microsecond.
        // Measure only the active stereo hop, excluding both FIR passes
        // and the mixer, which remain part of the full CPU1 peak.
        let us = |a: u32, b: u32| u16::try_from(b.wrapping_sub(a).div_ceil(24)).unwrap_or(u16::MAX);
        work.timings = [
            us(begin, analyzed),
            us(analyzed, rotated),
            us(rotated, inverted),
            us(inverted, fm1::time::cycles()),
        ];
        self.warm = (self.warm + 1).min(6);
        true
    }

    fn synthesize(&mut self, work: &Workspace, last: usize) {
        // At sample i the prior overlap lives at i + last. Reading
        // strictly ahead of the write cursor lets one array hold both
        // generations. A zero hop means the prior generation is stale.
        for i in 0..N {
            let earlier = if last != 0 && i + last < N {
                self.tail[i + last]
            } else {
                [0.; 2]
            };
            let [l, r] = work.time(i);
            // The unnormalized inverse contributes N, so divide by N
            // along with the synthesis Hann before summing the windows.
            let weight = Workspace::hann(i) * (1.0 / 1024.0);
            self.tail[i] = [earlier[0] + l * weight, earlier[1] + r * weight];
        }

        // At 48 kHz or a nonzero transposition the hop changes, so
        // the sum of squared Hann weights is no longer exactly 3/2.
        // At least 227 samples separate adjacent windows. At most
        // four earlier contributions can meet the current window.
        let end = self.residue + self.step * 256;
        let next = usize::try_from(end >> 16).expect("positive hop");
        if self.warm >= 4 {
            // The last center is strictly before the next hop plus
            // the left pad. Include the FIR's 32 right taps as well.
            // For quarter-window hops, summing four squared Hann
            // windows cancels the cosines at the first two harmonics,
            // leaving 4 * (1/4 + 1/8) = 3/2 in the complete overlap.
            let quarter = self.hops == [HOP; 4];
            for i in 0..next + 2 * PAD + 1 {
                let gain = if quarter && i < HOP {
                    2. / 3.
                } else {
                    let w = Workspace::hann(i);
                    let mut sum = w * w;
                    let mut j = i;
                    for &hop in &self.hops {
                        j += hop;
                        if j >= N {
                            break;
                        }
                        let w = Workspace::hann(j);
                        sum += w * w;
                    }
                    1.0 / sum
                };
                // Each finished PCM16 pair occupies half a float pair.
                // Write i only after reading i. This touches float indices
                // 0..192, all strictly before the next hop's first read
                // (floor(256 * 44100 / 44117.6 * 2^(-2/12)) = 227).
                const _: () = assert!(PCM <= 2 * 227);
                let [l, r] = self.tail[i];
                let pair = [quantize(l * gain), quantize(r * gain)];
                bytemuck::cast_slice_mut::<_, Pair>(&mut self.tail)[i] = pair;
            }
        }
        // Keep 32 samples of history for the FIR. Its last right-hand
        // taps use the partial sum before the next near-zero Hann onset.
        self.phase = (32 << 16) + self.residue;
        self.residue = end & 65535;
        let [a, b, c, _] = self.hops;
        self.hops = [next, a, b, c];
    }

    fn output(&mut self, out: &mut Stereo, blend: bool) {
        let bank = if self.rate48 {
            FractionalDelay::Hz48000
        } else {
            FractionalDelay::Hz44100
        };
        let finished = &bytemuck::cast_slice::<_, Pair>(&self.tail)[..PCM];
        for (i, sample) in out.iter_mut().enumerate() {
            let at = usize::try_from(self.phase >> 16).expect("positive phase")
                - FractionalDelay::CENTER;
            let pcm = finished[at..].first_chunk().expect("output guards");
            let phase = u16::try_from(self.phase & 65535).expect("fraction");
            let wet = bank.interpolate_stereo(pcm, phase);
            for side in 0..2 {
                // A short blend leaves the dry attack intact after
                // loading, toggling, or lifting a finger from a scratch.
                let value = if blend && i < 64 {
                    let dry = sample[side].inner();
                    dry + (((wet[side] - dry) * i32::try_from(i).expect("short ramp")) >> 6)
                } else {
                    wet[side]
                };
                sample[side] = I24::from_pcm_i32(value);
            }
            self.phase += self.step;
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Hann-normalized PCM16 saturates at either rail."
)]
fn quantize(x: f32) -> i16 {
    x as i16
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Steps are below 81000 and window offsets below 2048."
)]
fn rounded(x: f32) -> i32 {
    (x + 0.5_f32.copysign(x)) as i32
}

pub(crate) struct Buffers {
    decks: [Deck; 2],
    workspace: Workspace,
}
impl Buffers {
    pub(crate) const fn new() -> Self {
        Self {
            decks: [const { Deck::new() }; 2],
            workspace: Workspace::new(),
        }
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
        self.data.decks.each_ref().map(|deck| deck.warm >= 5)
    }
    pub(crate) fn take_timings(&mut self) -> [u16; 4] {
        core::mem::take(&mut self.data.workspace.timings)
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
        let deck = &mut self.data.decks[i];
        let selected = input.owner == i;
        let was_wet = deck.warm >= 5;
        // Wheel motion, reverse, pauses, and incomplete reads never
        // consume spectral history. A rim nudge still adjusts tempo.
        let forward =
            s.playing && !s.hold && s.scrub == 0 && window.active() && window.travel().is_none();
        if forward
            && s.key_lock
            && (!selected || input.valid)
            && let Some(fft) = &mut self.fft
        {
            if selected && !deck.analyze(input, s, &mut self.data.workspace, fft) {
                // A driver fault quarantines this engine. The dry path
                // uses the exact same cursor and never waits for a retry.
                self.fft = None;
            } else if deck.warm >= 5 {
                let blend = selected && deck.warm == 5;
                if blend {
                    window.render_prefix(&mut out[..64]);
                }
                deck.output(out, blend);
                return;
            } else {
                window.render(out);
                return;
            }
        }
        deck.reset();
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
