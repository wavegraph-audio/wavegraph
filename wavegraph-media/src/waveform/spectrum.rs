//! Three-band amplitude analysis of the loader's 44.1 kHz stereo PCM.

use super::{Crossover, DETAIL_FRAMES, PeakWindow};

/// Absolute bass, midrange, and treble levels, in PCM16 amplitude units.
pub(super) type Levels = [u16; 3];

#[derive(Debug, Default)]
pub(super) struct BandAnalyzer {
    // Q16 one-pole low-pass states for both crossover frequencies per channel.
    state: [Crossover; 2],
    sum: [u64; 3],
    pending: usize,
}

impl BandAnalyzer {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The filters are stable, and each nonnegative sum contains at most 128 stereo frames."
    )]
    pub(super) fn append(&mut self, pcm: &[[u8; 4]], bins: &mut Vec<Levels>) {
        if pcm.is_empty() {
            return;
        }
        if self.pending != 0 {
            bins.pop();
        }

        // Q16 alpha = round(65536 * (1 - exp(-2*pi*f/44100))) at
        // 220 Hz and 2500 Hz on the normalized PCM frame clock. Subtract
        // the low passes to form the middle band, and take the residual
        // above the upper filter as treble. Rectify each channel before
        // combining so antiphase stereo remains visible.
        for &[a, b, c, d] in pcm {
            for (sample, state) in [i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])]
                .into_iter()
                .zip(&mut self.state)
            {
                for (sum, level) in self.sum.iter_mut().zip(state.rectify(sample, false)) {
                    *sum += u64::from(level);
                }
            }
            self.pending += 1;
            if self.pending == DETAIL_FRAMES {
                bins.push(self.mean());
                self.pending = 0;
                self.sum = [0; 3];
            }
        }
        if self.pending != 0 {
            bins.push(self.mean());
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "A bin contains 1 to 128 frames of Q16 stereo magnitudes."
    )]
    fn mean(&self) -> Levels {
        let divisor = (2 * self.pending as u64) << 16;
        self.sum
            .map(|sum| u16::try_from((sum + divisor / 2) / divisor).expect("bounded PCM magnitude"))
    }
}

/// A prefix sum every 32 complete bins makes a whole-track overview cheap to
/// update during analysis. Coarse columns cover aligned blocks and at most
/// one incomplete block at the end of the track.
#[derive(Debug, Default)]
pub(super) struct Bands {
    pub(super) bins: Vec<Levels>,
    prefix: Vec<[u64; 3]>,
}

const BLOCK: usize = 32;

#[allow(
    clippy::arithmetic_side_effects,
    reason = "All indices refer to existing PCM bins. The sums cover a bounded in-memory clip."
)]
impl Bands {
    pub(super) fn from_bins(bins: Vec<Levels>) -> Self {
        Self {
            bins,
            prefix: Vec::new(),
        }
    }

    /// Index only final bins. The last partial bin can change on the next page.
    pub(super) fn index_complete(&mut self, frames: usize) {
        let full = (frames / DETAIL_FRAMES).min(self.bins.len());
        let mut sum = self.prefix.last().copied().unwrap_or_default();
        for group in self.bins[self.prefix.len() * BLOCK..full]
            .as_chunks::<BLOCK>()
            .0
        {
            for levels in group {
                for (sum, &level) in sum.iter_mut().zip(levels) {
                    *sum += u64::from(level);
                }
            }
            self.prefix.push(sum);
        }
    }

    fn prefix_at(&self, boundary: usize) -> [u64; 3] {
        boundary.checked_sub(1).map_or([0; 3], |i| self.prefix[i])
    }

    /// Weight the final short bin by its actual frame count.
    pub(super) fn window(&self, peaks: &PeakWindow) -> Vec<Levels> {
        let first = peaks.first_frame / DETAIL_FRAMES;
        if self.bins.is_empty() || peaks.peaks.is_empty() {
            return Vec::new();
        }
        let stride = peaks.frames_per_peak / DETAIL_FRAMES;
        if stride == 1 {
            return self.bins[first..][..peaks.peaks.len()].to_vec();
        }
        (first..self.bins.len())
            .step_by(stride)
            .take(peaks.peaks.len())
            .map(|start| {
                let end = (start + stride).min(self.bins.len());
                let mut sum = [0_u64; 3];
                let mut tail = start;
                if stride >= BLOCK {
                    // Pyramid strides are powers of two and the window begins
                    // on a stride boundary, so start is also block-aligned.
                    let block = (end / BLOCK).min(self.prefix.len());
                    let before = self.prefix_at(start / BLOCK);
                    let after = self.prefix_at(block);
                    sum = core::array::from_fn(|i| (after[i] - before[i]) * DETAIL_FRAMES as u64);
                    tail = block * BLOCK;
                }
                for (n, bin) in self.bins[tail..end].iter().enumerate() {
                    let weight =
                        (peaks.analyzed_frames - (tail + n) * DETAIL_FRAMES).min(DETAIL_FRAMES);
                    for (sum, &level) in sum.iter_mut().zip(bin) {
                        *sum += u64::from(level) * weight as u64;
                    }
                }
                let weight = (peaks.analyzed_frames.min(end.saturating_mul(DETAIL_FRAMES))
                    - start * DETAIL_FRAMES) as u64;
                sum.map(|value| {
                    u16::try_from((value + weight / 2) / weight).expect("mean of u16 values")
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SAMPLE_RATE;

    #[test]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Tiny deterministic test windows."
    )]
    fn coarse_windows_match_direct_frame_weighted_means() {
        let mut bands = Bands::default();
        for i in 0..130_u16 {
            bands.bins.push([i * 12, 3000 - i, i % 7]);
            // The last published bin has a single frame so far.
            let frames = usize::from(i) * DETAIL_FRAMES + 1;
            bands.index_complete(frames);
            for stride in [1, 2, 16, 32, 64, 128] {
                let first = usize::from(i) / stride * stride;
                let data = PeakWindow {
                    first_frame: first * DETAIL_FRAMES,
                    frames_per_peak: stride * DETAIL_FRAMES,
                    analyzed_frames: frames,
                    peaks: vec![(0, 0)],
                };
                let weight = frames - data.first_frame;
                let expected = core::array::from_fn(|band| {
                    let sum: usize = (data.first_frame..frames)
                        .map(|frame| usize::from(bands.bins[frame / DETAIL_FRAMES][band]))
                        .sum();
                    u16::try_from((sum + weight / 2) / weight).expect("mean of u16")
                });
                assert_eq!(bands.window(&data), [expected]);
            }
        }
    }

    #[test]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "Bounded test tones and short accumulations."
    )]
    fn recognizes_low_mid_and_high_tones_in_antiphase_stereo() {
        for (band, hz) in [60., 850., 9500.].into_iter().enumerate() {
            let pcm: Vec<_> = (0..4001)
                .map(|i| {
                    let t = f64::from(i) / f64::from(SAMPLE_RATE);
                    let sample = ((hz * t * core::f64::consts::TAU).sin() * 10000.) as i16;
                    let [a, b] = sample.to_le_bytes();
                    let [c, d] = (-sample).to_le_bytes();
                    [a, b, c, d]
                })
                .collect();
            let mut whole = Vec::new();
            BandAnalyzer::default().append(&pcm, &mut whole);
            let mut split = Vec::new();
            let mut analyzer = BandAnalyzer::default();
            for chunk in pcm.chunks(71) {
                analyzer.append(chunk, &mut split);
            }
            assert_eq!(whole, split);
            let mut sums = [0_usize; 3];
            for bin in &whole[3..] {
                for (sum, &level) in sums.iter_mut().zip(bin) {
                    *sum += usize::from(level);
                }
            }
            assert_eq!(sums[band], *sums.iter().max().expect("three bands"));
            assert!(sums[band] > 0);
        }
    }
}
