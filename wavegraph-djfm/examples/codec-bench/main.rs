//! Time complete stereo packet decodes from SRAM, without USB, mixer, or DAC work.
//! See README.md for the fixtures, timing boundaries, and comparison procedure.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]
#![forbid(unsafe_code)]

use core::hint::black_box;
use wavegraph_flac::{FlacFrameDecoder, FlacStreamInfo};
use wavegraph_mp3::{Mp3FrameDecoder, Mp3FrameInfo};

#[cfg(target_os = "none")]
mod board;

const PASSES: u32 = 5;
const MP3: usize = 1152;
const FLAC: usize = 4096;

struct Case {
    label: &'static str,
    bytes: &'static [u8],
    // Full-table and compact-table references, in that order. The two
    // FLAC columns must agree, including the low bits of 24-bit samples.
    sums: [u32; 2],
}

// Pin the selected kernel independently of the table size. Changing the
// order of the float operations changes low bits even for MP128, where
// the two magnitude tables agree. A fallback to the other DCT must fail.
#[cfg(not(feature = "fft-dct"))]
const MP3_SUMS: [[u32; 2]; 3] = [
    [0x1dc0_eec4; 2],
    [0x4c87_ccdc, 0x0bf7_d37b],
    [0xf524_a5b7, 0x1079_9902],
];
#[cfg(feature = "fft-dct")]
const MP3_SUMS: [[u32; 2]; 3] = [
    [0x3ff0_cb3b; 2],
    [0x579e_766b, 0xf9ca_feae],
    [0xe379_562f, 0xf569_202d],
];

const PCM16: [u32; 2] = [0xadd1_efe7; 2];
static CASES: [Case; 8] = [
    Case {
        label: "MP128",
        bytes: include_bytes!("data/noise-128k.mp3"),
        sums: MP3_SUMS[0],
    },
    Case {
        label: "MP192",
        bytes: include_bytes!("data/transient-192k.mp3"),
        sums: MP3_SUMS[1],
    },
    Case {
        label: "MP320",
        bytes: include_bytes!("data/sweep-320k.mp3"),
        sums: MP3_SUMS[2],
    },
    Case {
        label: "FIX0",
        bytes: include_bytes!("data/fixed-0-16.flac"),
        sums: PCM16,
    },
    Case {
        label: "FIX4",
        bytes: include_bytes!("data/fixed-4-16.flac"),
        sums: PCM16,
    },
    Case {
        label: "LPC8",
        bytes: include_bytes!("data/levinson-8-16.flac"),
        sums: PCM16,
    },
    Case {
        label: "LPC12",
        bytes: include_bytes!("data/levinson-12-24.flac"),
        sums: [0x7bf0_6131; 2],
    },
    Case {
        label: "LPC32",
        bytes: include_bytes!("data/levinson-32-16.flac"),
        sums: PCM16,
    },
];

// Keep the entire stream in SRAM so that the timer sees the same input
// memory as the USB browser. The largest fixture is a single FIX0 frame.
struct Work {
    compact: Option<bool>,
    input: [u8; 17_000],
    decoder: Mp3FrameDecoder,
    scratch: [f32; Mp3FrameDecoder::SCRATCH_LEN],
    mp3: [[f32; MP3]; 2],
    flac: [[i32; FLAC]; 2],
}

impl Work {
    const fn new() -> Self {
        Self {
            compact: None,
            input: [0; 17_000],
            decoder: Mp3FrameDecoder::new(),
            scratch: [0.0; Mp3FrameDecoder::SCRATCH_LEN],
            mp3: [[0.0; MP3]; 2],
            flac: [[0; FLAC]; 2],
        }
    }

    fn measure(&mut self, case: &Case) -> Option<Times> {
        let input = self.input.get_mut(..case.bytes.len())?;
        input.copy_from_slice(case.bytes);
        let mut times = Times::default();
        for pass in 0..=PASSES {
            let mut sum = 0x811c_9dc5;
            if input.starts_with(b"fLaC") {
                // The only metadata block is the 34-byte STREAMINFO. As on
                // the player, decode_into includes both frame CRC checks.
                let info = FlacStreamInfo::parse(input.get(8..42)?).ok()?;
                let mut decoder = FlacFrameDecoder::try_new(&info).ok()?;
                let packet = black_box(&input[42..]);
                let [l, r] = &mut self.flac;
                let mut planes = [l.as_mut_slice(), r.as_mut_slice()];
                times.packet(pass, FLAC, || decoder.decode_into(packet, &mut planes).ok())?;
                sum = checksum(
                    sum,
                    self.flac.as_flattened().iter().map(|v| v.cast_unsigned()),
                );
            } else {
                // Reset only between complete streams. Ten consecutive
                // packets exercise the reservoir and both synthesis histories.
                self.decoder.reset();
                let mut stream: &[u8] = input;
                for _ in 0..10 {
                    let info = Mp3FrameInfo::parse(*stream.first_chunk()?).ok()?;
                    let (packet, rest) = stream.split_at_checked(info.frame_len)?;
                    stream = rest;
                    let packet = black_box(packet);
                    let [l, r] = &mut self.mp3;
                    let mut planes = [l.as_mut_slice(), r.as_mut_slice()];
                    times.packet(pass, MP3, || {
                        #[cfg(feature = "fft-dct")]
                        let result = self.decoder.decode_with_dct4(
                            packet,
                            &mut planes,
                            &mut self.scratch,
                            wavegraph_mp3::fft_dct4,
                        );
                        #[cfg(not(feature = "fft-dct"))]
                        let result = self.decoder.decode_with_scratch(
                            packet,
                            &mut planes,
                            &mut self.scratch,
                        );
                        result.ok()
                    })?;
                    sum = checksum(sum, self.mp3.as_flattened().iter().map(|v| v.to_bits()));
                }
                if !stream.is_empty() {
                    return None;
                }
            }
            // The transient and sweep distinguish the two magnitude tables.
            // Once one identifies the mode, require the same reference for
            // every pass and for every later stream, including its warmup.
            if case.sums[0] != case.sums[1] {
                self.compact.get_or_insert(sum == case.sums[1]);
            }
            if sum != case.sums[usize::from(self.compact.unwrap_or(false))] {
                return None;
            }
        }
        Some(times)
    }
}

// Rotate between words so even left-aligned FLAC samples affect all 32 bits.
fn checksum(start: u32, samples: impl Iterator<Item = u32>) -> u32 {
    samples.fold(start, |sum, word| {
        (sum.rotate_left(7) ^ word).wrapping_mul(0x0100_0193)
    })
}

#[derive(Default)]
struct Times {
    count: u32,
    total: u64,
    peak: u32,
}

impl Times {
    fn packet(
        &mut self,
        pass: u32,
        expected: usize,
        decode: impl FnOnce() -> Option<usize>,
    ) -> Option<()> {
        // Measure the decoder call only. TIMER4 wraps about every 179 s.
        // A single packet fits in one period even at the slowest tested rate.
        #[cfg(target_os = "none")]
        let start = fm1::time::cycles();
        #[cfg(not(target_os = "none"))]
        let start = std::time::Instant::now();
        let frames = black_box(decode());
        #[cfg(target_os = "none")]
        let elapsed = fm1::time::cycles().wrapping_sub(start);
        #[cfg(not(target_os = "none"))]
        let elapsed = u32::try_from(start.elapsed().as_nanos()).ok()?;

        if frames != Some(expected) || elapsed == 0 {
            return None;
        }
        if pass != 0 {
            self.count = self.count.checked_add(1)?;
            self.total = self.total.checked_add(u64::from(elapsed))?;
            self.peak = self.peak.max(elapsed);
        }
        Some(())
    }

    fn mean(&self) -> u32 {
        let ticks = self
            .total
            .checked_div(u64::from(self.count))
            .expect("timed packets");
        u32::try_from(ticks).expect("mean cannot exceed peak")
    }
}

#[cfg(not(target_os = "none"))]
fn main() {
    let mut work = Work::new();
    println!("case   packets    mean ns    peak ns");
    for case in &CASES {
        let times = work.measure(case).expect(case.label);
        println!(
            "{:6} {:7} {:10} {:10}",
            case.label,
            times.count,
            times.mean(),
            times.peak
        );
    }
}

#[test]
fn all_packets_match_reference() {
    let mut work = Work::new();
    for case in &CASES {
        let times = work.measure(case).expect(case.label);
        let packets = if case.bytes.starts_with(b"fLaC") {
            1
        } else {
            10
        };
        assert_eq!(
            times.count,
            PASSES.checked_mul(packets).expect("packet count")
        );
        assert!(times.mean() <= times.peak);
    }
    assert!(work.compact.is_some());
}
