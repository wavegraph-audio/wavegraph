//! Incremental minimum/maximum waveform analysis.

use core::num::NonZeroUsize;

#[cfg(feature = "alloc")]
mod pyramid;
#[cfg(feature = "alloc")]
pub use pyramid::{PeakPyramid, PeakWindow};
#[cfg(feature = "std")]
mod shared;
#[cfg(feature = "std")]
mod spectrum;
#[cfg(feature = "std")]
pub use shared::Waveform;

/// Minimum and maximum PCM16 sample over a time bin, across all channels.
pub type Peak = (i16, i16);
/// Default number of frames per finest-resolution bin.
pub const DETAIL_FRAMES: usize = 128;

/// Streaming 220 Hz and 2,500 Hz low-pass filters for one PCM16 channel.
/// Keep a separate filter per channel. Reset at discontinuities.
#[derive(Clone, Copy, Debug, Default)]
pub struct Crossover {
    low: i32,
    upper: i32,
}

impl Crossover {
    /// Both filters at rest.
    pub const ZERO: Self = Self { low: 0, upper: 0 };

    /// Return rectified bass, midrange, and treble in Q16 PCM units.
    /// Use `rate48` for 48 kHz and clear it for 44.1 kHz.
    #[inline]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Products are bounded by 19639 * 65535. Each update stays between the state and input."
    )]
    pub fn rectify(&mut self, sample: i16, rate48: bool) -> [u32; 3] {
        // At sample rate R a pole at f Hz retains exp(-2*pi*f/R) of
        // its error each sample. Round 65536 * (1 - exp(-2*pi*f/R))
        // to obtain the correction gain for each cutoff.
        let (a, b) = if rate48 {
            (1_860, 18_291)
        } else {
            (2_022, 19_639)
        };

        // For y = q * 65536 + r with 0 <= r < 65536, the correction
        // floor(gain * (sample - y/65536)) equals
        // gain * (sample - q) - ceil(gain * r / 65536).
        // The split avoids a wide multiply even across opposite rails.
        let step = |y: i32, gain: i32| {
            let whole = gain * (i32::from(sample) - (y >> 16));
            let fraction = (gain * (y & 65535) + 65535) >> 16;
            y + (whole - fraction)
        };
        self.low = step(self.low, a);
        self.upper = step(self.upper, b);

        // Before rectification the three bands add back to the input.
        let x = i32::from(sample) << 16;
        [
            self.low.unsigned_abs(),
            self.upper.abs_diff(self.low),
            x.abs_diff(self.upper),
        ]
    }
}

fn merge(a: Peak, b: Peak) -> Peak {
    (a.0.min(b.0), a.1.max(b.1))
}

/// Allocation-free analyzer for one resolution of waveform peaks.
///
/// Each call consumes one complete frame. The host can pause at any frame,
/// choose the number of frames processed per scheduling step, and write
/// completed peaks to a fixed buffer, ring buffer, or other component storage.
/// An incomplete bin is retained across calls and can be inspected while
/// analysis continues.
#[derive(Clone, Copy, Debug)]
pub struct PeakAccumulator {
    frames_per_peak: NonZeroUsize,
    pending: usize,
    peak: Option<Peak>,
}

impl PeakAccumulator {
    /// Start a new analysis at the given nonzero resolution.
    #[must_use]
    pub const fn new(frames_per_peak: NonZeroUsize) -> Self {
        Self {
            frames_per_peak,
            pending: 0,
            peak: None,
        }
    }

    /// Number of frames represented by a full bin.
    #[must_use]
    pub const fn frames_per_peak(&self) -> NonZeroUsize {
        self.frames_per_peak
    }

    /// Consume a mono or multichannel PCM16 frame, returning a completed bin.
    /// An empty frame is ignored. All frames in a stream must have the same
    /// channel layout.
    pub fn push_frame(&mut self, samples: &[i16]) -> Option<Peak> {
        let (&first, rest) = samples.split_first()?;
        let peak = rest.iter().fold((first, first), |peak, &sample| {
            merge(peak, (sample, sample))
        });
        self.peak = Some(self.peak.map_or(peak, |previous| merge(previous, peak)));
        self.pending = self.pending.saturating_add(1);
        if self.pending == self.frames_per_peak.get() {
            self.finish()
        } else {
            None
        }
    }

    /// Consume one interleaved stereo PCM16LE frame.
    pub fn push_stereo_pcm16le(&mut self, [a, b, c, d]: [u8; 4]) -> Option<Peak> {
        self.push_frame(&[i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])])
    }

    /// Peek at the current incomplete bin without discarding it.
    #[must_use]
    pub const fn partial(&self) -> Option<Peak> {
        self.peak
    }

    /// Take the final short bin, if any, and reset the accumulator.
    /// Call only at the end of a clip (or to start a new bin explicitly).
    pub fn finish(&mut self) -> Option<Peak> {
        self.pending = 0;
        self.peak.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "A Q16 PCM difference times either gain fits i64."
    )]
    fn crossover_matches_wide_reference_at_both_rates() {
        for (rate48, a, b) in [(false, 2022, 19639), (true, 1860, 18291)] {
            let mut actual = Crossover::ZERO;
            let (mut low, mut upper) = (0_i64, 0_i64);
            for sample in [i16::MIN, i16::MAX, -1, 0, 1]
                .into_iter()
                .cycle()
                .take(4096)
            {
                let x = i64::from(sample) << 16;
                low += (a * (x - low)) >> 16;
                upper += (b * (x - upper)) >> 16;
                assert_eq!(
                    actual.rectify(sample, rate48).map(u64::from),
                    [low.unsigned_abs(), upper.abs_diff(low), x.abs_diff(upper)]
                );
            }
        }
    }

    #[test]
    fn analysis_can_pause_at_arbitrary_frames_with_fixed_storage() {
        let mut accumulator = PeakAccumulator::new(NonZeroUsize::new(3).expect("nonzero"));
        let mut peaks = [(0, 0); 3];
        let mut count = 0_usize;
        let frames = [
            [-4, 9],
            [3, -12],
            [17, 1],
            [-1, -2],
            [6, 7],
            [8, -9],
            [2, 4],
        ];
        // A scheduler can give the analyzer a different budget on each wake.
        for chunk in [&frames[..2], &frames[2..6], &frames[6..]] {
            for frame in chunk {
                if let Some(peak) = accumulator.push_frame(frame) {
                    peaks[count] = peak;
                    count = count.saturating_add(1);
                }
            }
        }
        peaks[count] = accumulator.finish().expect("short final bin");
        assert_eq!(peaks, [(-12, 17), (-9, 8), (2, 4)]);
        assert_eq!(accumulator.finish(), None);
    }

    #[test]
    fn mono_and_stereo_preserve_transients_and_partial_bins() {
        let mut accumulator = PeakAccumulator::new(NonZeroUsize::new(2).expect("nonzero"));
        assert_eq!(accumulator.push_frame(&[-12]), None);
        assert_eq!(accumulator.partial(), Some((-12, -12)));
        assert_eq!(accumulator.push_frame(&[7]), Some((-12, 7)));
        assert_eq!(accumulator.partial(), None);
        assert_eq!(accumulator.push_stereo_pcm16le([0, 128, 255, 127]), None);
        assert_eq!(accumulator.finish(), Some((i16::MIN, i16::MAX)));
    }
}
