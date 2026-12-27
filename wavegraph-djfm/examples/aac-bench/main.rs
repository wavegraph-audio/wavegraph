//! Compare stereo AAC-LC decoding with portable, AC791N, and mixed FFTs.
//! See README.md for the timing boundary and the host arithmetic model.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]
#![forbid(unsafe_code)]
#![allow(
    clippy::arithmetic_side_effects,
    reason = "The board times 135 packets of 1024 frames and at most 16 jobs each. Totals use u64."
)]

use core::hint::black_box;
use num_complex::Complex32;
#[cfg(all(test, not(target_os = "none")))]
use wavegraph_aac::AacFrameDecoder;
use wavegraph_aac::{AacScratch, AacStreamDecoder};
use wavegraph_codec::Error;
use wavegraph_fft::ac791n::{ComplexFft, Engine};

#[cfg(target_os = "none")]
mod board;
#[cfg(not(target_os = "none"))]
#[path = "../../../wavegraph-fft/tests/ac791n/model.rs"]
mod model;

// Each ADTS packet contains one stereo pair with a shared window.
// START, SHORT, STOP, START, SHORT, SHORT. The final packet has
// empty spectra. Check its retained overlap but exclude its timing.
const INPUT: &[u8; 1644] = include_bytes!("../../../codecs/wavegraph-aac/tests/data/stereo.aac");
const LENGTHS: [usize; 6] = [512, 64, 512, 512, 64, 64];
const TOLERANCE: f32 = 0.0001;
type Stereo = [[f32; 1024]; 2];

struct Buffers {
    input: [u8; INPUT.len()],
    reference: [Stereo; LENGTHS.len()],
    pcm: [[f32; 4608]; 2],
}

impl Buffers {
    const fn new() -> Self {
        Self {
            input: [0; INPUT.len()],
            reference: [[[0.0; 1024]; 2]; LENGTHS.len()],
            pcm: [[0.0; 4608]; 2],
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Timing {
    total: u64,
    peak: u32,
    count: u32,
}

impl Timing {
    fn record(&mut self, ticks: u32) {
        self.total += u64::from(ticks);
        self.peak = self.peak.max(ticks);
        self.count += 1;
    }

    fn mean(&self) -> u32 {
        u32::try_from(self.total / u64::from(self.count)).expect("mean fits the peak")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Software,
    Hardware,
    LongOnly,
}

#[derive(Default)]
struct Report {
    // For each backend, keep separate 512 and 64 timings, then an
    // aggregate weighted by the actual number of packets of each kind.
    times: [[Timing; 3]; 3],
    peak_error: f32,
    jobs: u32,
}

// Count actual completions. The adapter can skip a transform of silence.
struct Counted<E> {
    engine: E,
    jobs: u32,
}

impl<P, E: Engine<P>> Engine<P> for Counted<E> {
    type Error = E::Error;

    fn words(&mut self) -> Result<&mut [i32], Self::Error> {
        self.engine.words()
    }

    fn run(&mut self, plan: P) -> Result<(), Self::Error> {
        self.engine.run(plan)?;
        self.jobs += 1;
        Ok(())
    }
}

// The fixture uses one raw AAC block after each seven-byte, CRC-free
// ADTS header. Its 13-bit length includes the header itself.
fn next_packet<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], &'static str> {
    let header = input.first_chunk::<7>().ok_or("SHORT HEADER")?;
    let len = (usize::from(header[3] & 3) << 11)
        | (usize::from(header[4]) << 3)
        | usize::from(header[5] >> 5);
    let (unit, rest) = input.split_at_checked(len).ok_or("SHORT PACKET")?;
    *input = rest;
    unit.get(7..).ok_or("BAD HEADER")
}

fn measure<P: Copy, E: Engine<P>>(
    decoder: &mut AacStreamDecoder,
    buffers: &mut Buffers,
    engine: E,
    plans: [ComplexFft<P>; 2],
    mut clock: impl FnMut() -> u32,
    passes: usize,
) -> Result<Report, &'static str> {
    let mut device = Counted { engine, jobs: 0 };
    let mut report = Report::default();
    let mut expected_jobs = [0; LENGTHS.len()];
    buffers.input.copy_from_slice(INPUT);

    // Borrow the two 4608-word planes used by DJFM. Reserve the first
    // 1024 samples of each for output. The left tail fits one 2048-word
    // IMDCT and 512 complex values. Both spectra fit in the right tail.
    let [left, right] = &mut buffers.pcm;
    let (left, synthesis) = left.split_at_mut(1024);
    let (right, bins) = right.split_at_mut(1024);
    let (pcm, work) = synthesis.split_at_mut(2048);
    let work = bytemuck::try_cast_slice_mut::<f32, Complex32>(work).map_err(|_| "ALIGN")?;
    let (bins, _) = bins.as_chunks_mut::<1024>();
    let mut scratch = AacScratch {
        spectra: bins.first_chunk_mut().ok_or("BINS")?,
        pcm: pcm.try_into().map_err(|_| "IMDCT")?,
        work: work.first_chunk_mut().ok_or("FFT WORK")?,
    };

    // The warmup captures reference PCM and nonzero FFT counts. Rotate
    // pass order to balance cache effects. Each mode replays the same
    // packets into the same PCM planes, retaining delay between packets.
    let mut modes = [Mode::Software, Mode::Hardware, Mode::LongOnly];
    for pass in 0..=passes {
        for mode in modes {
            decoder.reset();
            let mut stream = buffers.input.as_slice();
            for (i, n) in LENGTHS.into_iter().enumerate() {
                let packet = black_box(next_packet(&mut stream)?);
                let mut planes = [&mut *left, &mut *right];
                let row = usize::from(n == 64);
                let offload = mode == Mode::Hardware || (mode == Mode::LongOnly && n == 512);
                let mut calls = 0;
                device.jobs = 0;

                // TIMER4 wraps after about 179 seconds at 24 MHz. A single
                // call includes spectral decoding, integer conversion,
                // any hardware waits, both rotations, and overlap-add.
                let start = clock();
                let frames = if offload {
                    let forward = |block: &mut [Complex32]| {
                        calls += 1;
                        // The adapter skips silent blocks. Count active
                        // inputs once, outside the recorded passes.
                        if pass == 0 && mode == Mode::Hardware {
                            let active = block.iter().any(|z| z.re != 0.0 || z.im != 0.0);
                            expected_jobs[i] += u32::from(active);
                        }
                        plans[row]
                            .process(&mut device, block)
                            .map_err(|_| Error::LimitError("FFT failed"))
                    };
                    decoder.decode_with_scratch_and_fft(packet, &mut planes, &mut scratch, forward)
                } else {
                    decoder.decode_with_scratch(packet, &mut planes, &mut scratch)
                };
                let frames = black_box(frames);
                let _ = black_box(&planes);
                let elapsed = clock().wrapping_sub(start);
                if frames != Ok(1024) || elapsed == 0 {
                    return Err(if offload { "HW DECODE" } else { "SW DECODE" });
                }

                // A stereo pair contributes 2048 real coefficients and
                // each transform consumes 2n. Detect skipped jobs even
                // when software fallback would give matching PCM.
                if offload && (calls != 1024 / n || device.jobs != expected_jobs[i]) {
                    return Err("FFT JOB COUNT");
                }
                if !stream.is_empty() {
                    if offload && device.jobs == 0 {
                        return Err("NO HW JOB");
                    }
                    if pass != 0 {
                        let times = &mut report.times[mode as usize];
                        times[row].record(elapsed);
                        times[2].record(elapsed);
                        report.jobs += device.jobs;
                    }
                }

                // Compare both channels after synthesis. Reject nonfinite
                // deltas explicitly, since max can discard a NaN.
                let reference = &mut buffers.reference[i];
                for (ch, plane) in planes.into_iter().enumerate() {
                    if pass == 0 && mode == Mode::Software {
                        reference[ch].copy_from_slice(plane);
                    }
                    for (j, &got) in plane.iter().enumerate() {
                        let want = reference[ch][j];
                        let error = (got - want).abs();
                        let changed = mode == Mode::Software && got.to_bits() != want.to_bits();
                        if !error.is_finite() || changed {
                            return Err("INVALID PCM");
                        }
                        report.peak_error = report.peak_error.max(error);
                    }
                }
            }
            if !stream.is_empty() {
                return Err("EXTRA PACKET");
            }
        }
        modes.rotate_left(1);
    }
    Ok(report)
}

#[cfg(not(target_os = "none"))]
fn simulate(engine: model::Mock) -> Result<Report, &'static str> {
    use wavegraph_fft::FftDirection;

    // Model integer packing and gain with independent Fourier sums.
    // A deterministic tick source also exercises wraparound on the host.
    let mut decoder = AacStreamDecoder::from_adts(44_100, 2).map_err(|_| "AAC CONFIG")?;
    let plan = |n| ComplexFft::new(n, FftDirection::Forward, model::Config::complex);
    let long = plan(512).ok_or("FFT 512 PLAN")?;
    let short = plan(64).ok_or("FFT 64 PLAN")?;
    // Three modes read the clock twice for each warmup packet.
    // Place the first recorded start at MAX and its end after wrap.
    let mut ticks = u32::MAX - (3 * 6 * 2 + 1) * 24;
    measure(
        &mut decoder,
        &mut Buffers::new(),
        engine,
        [long, short],
        || {
            ticks = ticks.wrapping_add(24);
            ticks
        },
        1,
    )
}

#[cfg(not(target_os = "none"))]
fn main() {
    compare_all_modes();
}

#[cfg(not(target_os = "none"))]
#[cfg_attr(test, test)]
fn compare_all_modes() {
    let report = simulate(model::Mock::default()).expect("AAC decode");
    for times in report.times {
        for (time, count) in times.iter().zip([3, 2, 5]) {
            assert_eq!(time.count, count);
            assert_eq!((time.mean(), time.peak), (24, 24));
        }
    }
    assert!(report.jobs > 0);
    assert!(report.peak_error <= TOLERANCE, "{}", report.peak_error);
    println!(
        "Model only, {} jobs, peak PCM error {:.8}",
        report.jobs, report.peak_error
    );
}

#[cfg(all(test, not(target_os = "none")))]
#[test]
fn failed_job_stops_the_run() {
    let engine = model::Mock {
        fail: true,
        ..model::Mock::default()
    };
    assert!(matches!(simulate(engine), Err("HW DECODE")));
}

#[cfg(all(test, not(target_os = "none")))]
#[test]
fn configured_engine_follows_long_and_short_windows() {
    use wavegraph_fft::{FftDirection::Forward, ac791n::ForwardEngine};

    let mut engine = model::Mock::default();
    let plans =
        [512, 64].map(|n| ComplexFft::new(n, Forward, model::Config::complex).expect("plan"));
    let fft = ForwardEngine::new(&plans, &mut engine).expect("prepared engine");
    let mut software = AacFrameDecoder::from_adts(44_100, 2).expect("AAC");
    let mut hardware = AacFrameDecoder::from_adts(44_100, 2)
        .expect("AAC")
        .with_fft(fft)
        .expect("both schedules");
    let mut stream = INPUT.as_slice();
    for _ in LENGTHS {
        let packet = next_packet(&mut stream).expect("fixture");
        let mut expected = [[0.0; 1024]; 2];
        let mut actual = [[0.0; 1024]; 2];
        software
            .decode_into(
                packet,
                &mut expected.each_mut().map(|channel| &mut channel[..]),
            )
            .expect("software decode");
        hardware
            .decode_into(
                packet,
                &mut actual.each_mut().map(|channel| &mut channel[..]),
            )
            .expect("hardware model");
        for (a, b) in expected.as_flattened().iter().zip(actual.as_flattened()) {
            assert!((a - b).abs() <= TOLERANCE);
        }
    }
    assert!(engine.calls > 0);
}
