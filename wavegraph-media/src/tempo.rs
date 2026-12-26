//! Estimate a recording's predominant pulse from consecutive PCM.
//!
//! A 100 Hz onset envelope records positive changes in bass and low-midrange
//! amplitude. Running autocorrelations at one, two, and three beat intervals
//! distinguish repeated pulses from isolated transients. Only three seconds
//! of envelope history and fixed-size correlation sums are retained. A separate
//! attack detector timestamps the first transient on the original PCM clock.

mod transient;

use crate::{Analyzer, FRAME_BYTES, SAMPLE_RATE};
use transient::FirstTransient;

const TICK_HZ: u32 = 100;
// 30..=100 envelope ticks per beat covers 200 down to 60 BPM.
const FASTEST: usize = 30;
const SLOWEST: usize = 100;
const LAGS: usize = SLOWEST * 3 + 3;
const MIN_TICKS: u32 = 600;

/// Predominant tempo of the source recording, in tenths of a beat per minute.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TempoEstimate(u16);

impl TempoEstimate {
    /// BPM multiplied by ten, suitable for fixed-point display.
    #[must_use]
    pub const fn tenths(self) -> u16 {
        self.0
    }
}

/// Incremental 60–200 BPM detector. Each instance follows one clip revision.
/// A host can publish [`Self::estimate`] while analysis continues.
/// All storage is inline, including when the `alloc` feature is enabled.
#[derive(Debug)]
pub struct TempoDetector {
    transient: FirstTransient,
    pulse: PulseDetector,
}

/// The tempo estimator alone, for embedded hosts that do not need the
/// first attack's sample position. Its history is measured in 10 ms
/// bins, so storage stays constant at every supported sample rate. Use
/// [`Self::new`] for stereo or [`Self::mono`] for a single input channel.
#[derive(Debug)]
pub struct PulseDetector<const CHANNELS: usize = 2> {
    rate: u32,
    phase: u32,
    filter_shift: u32,
    bass: [i32; CHANNELS],
    mid: [i32; CHANNELS],
    level: [u32; 2],
    previous: [u32; 2],
    history: [u8; LAGS],
    correlation: [u32; LAGS],
    ticks: u32,
    sum: u32,
    power: u32,
    estimate: Option<TempoEstimate>,
}

impl Default for TempoDetector {
    fn default() -> Self {
        Self::new(SAMPLE_RATE).expect("supported desktop PCM rate")
    }
}

impl TempoDetector {
    /// Start a fresh detector at the rate of the PCM supplied by the host.
    /// Accepts 8–192 kHz inclusive.
    #[must_use]
    pub const fn new(rate: u32) -> Option<Self> {
        match PulseDetector::new(rate) {
            Some(pulse) => Some(Self {
                transient: FirstTransient::new(rate),
                pulse,
            }),
            None => None,
        }
    }

    /// Current estimate, first evaluated after six seconds and then every
    /// two seconds. Weak or insufficient rhythmic evidence returns `None`.
    #[must_use]
    pub const fn estimate(&self) -> Option<TempoEstimate> {
        self.pulse.estimate()
    }

    /// Frame of the first significant attack in the decoded stereo stream.
    /// Available after up to eight milliseconds of lookahead or at EOF. Once
    /// published, the anchor stays fixed. A quiet recording can have no anchor.
    #[must_use]
    pub const fn first_transient_frame(&self) -> Option<usize> {
        self.transient.anchor
    }

    /// Consume one stereo frame. Rectify each channel before combining them
    /// so hard-panned and opposite-polarity drums retain their transients.
    pub fn push_frame(&mut self, samples: [i16; 2]) {
        if self.transient.anchor.is_none() {
            self.transient.push(samples);
        }
        self.pulse.push_frame(samples);
    }
}

impl PulseDetector {
    /// Start a stereo detector at the decoded sample rate in Hz, from 8 to 192 kHz.
    #[must_use]
    pub const fn new(rate: u32) -> Option<Self> {
        Self::at_rate(rate)
    }

    /// Start a mono detector at 8 to 192 kHz. The per-band maximum of
    /// two identical channels equals the level of either channel, so a
    /// mono source only needs one pair of filters per frame.
    #[must_use]
    pub const fn mono(rate: u32) -> Option<PulseDetector<1>> {
        PulseDetector::at_rate(rate)
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Both filters stay inside the PCM16 range. Phase is bounded by the PCM rate plus 100, and accumulated 8-bit products are halved at 32768 ticks."
)]
impl<const CHANNELS: usize> PulseDetector<CHANNELS> {
    const fn at_rate(rate: u32) -> Option<Self> {
        if rate < 8_000 || rate > 192_000 {
            return None;
        }
        Some(Self {
            rate,
            phase: 0,
            filter_shift: (rate / 600).ilog2(),
            bass: [0; CHANNELS],
            mid: [0; CHANNELS],
            level: [0; 2],
            previous: [0; 2],
            history: [0; LAGS],
            correlation: [0; LAGS],
            ticks: 0,
            sum: 0,
            power: 0,
            estimate: None,
        })
    }

    /// Current estimate, first evaluated after six seconds and then every
    /// two seconds. Weak or insufficient rhythmic evidence returns `None`.
    #[must_use]
    pub const fn estimate(&self) -> Option<TempoEstimate> {
        self.estimate
    }

    /// Consume one PCM16 frame. The channels have independent filters,
    /// then each band retains its largest magnitude across all channels.
    pub fn push_frame(&mut self, samples: [i16; CHANNELS]) {
        for ((bass, mid), sample) in self.bass.iter_mut().zip(&mut self.mid).zip(samples) {
            let x = i32::from(sample);
            *bass += (x - *bass) >> self.filter_shift;
            *mid += (x - *mid) >> (self.filter_shift - 2);
            self.level[0] = self.level[0].max(bass.unsigned_abs());
            self.level[1] = self.level[1].max(mid.unsigned_abs());
        }
        self.phase += TICK_HZ;
        if self.phase >= self.rate {
            self.phase -= self.rate;
            let [bass, mid] = core::array::from_fn(|i| {
                let level = self.level[i];
                let rise = level.saturating_sub(self.previous[i] + self.previous[i] / 8 + 24);
                self.previous[i] = level;
                self.level[i] = 0;
                rise
            });
            // Compression limits the influence of a single very loud hit.
            let onset = u8::try_from((bass + 2 * mid).isqrt()).unwrap_or(u8::MAX);
            self.tick(onset);
        }
    }

    fn tick(&mut self, onset: u8) {
        let x = u32::from(onset);
        if x != 0 {
            for (sum, &previous) in self.correlation.iter_mut().zip(&self.history) {
                *sum += x * u32::from(previous);
            }
            self.sum += x;
            self.power += x * x;
        }
        self.history.copy_within(..LAGS - 1, 1);
        self.history[0] = onset;
        self.ticks += 1;
        if self.ticks >= MIN_TICKS && self.ticks.is_multiple_of(200) {
            self.estimate = self.score();
        }
        if self.ticks == 32_768 {
            self.ticks /= 2;
            self.sum /= 2;
            self.power /= 2;
            for sum in &mut self.correlation {
                *sum /= 2;
            }
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Only relative correlation scores need float precision. The clamped period produces 600..=2000 tenths of BPM."
    )]
    fn score(&self) -> Option<TempoEstimate> {
        let ticks = self.ticks as f32;
        let sum = self.sum as f32;
        let power = self.power as f32;
        // Reject silence and clips where only a handful of bins carry energy.
        if self.ticks < MIN_TICKS || sum * sum < 6.0 * power || power == 0.0 {
            return None;
        }
        let chance = sum * sum / ticks;
        let variance = power - chance;
        let corr = |lag: usize| self.correlation[lag - 1] as f32;
        // Smooth across adjacent 10 ms bins so fractional periods still vote
        // at long lags. Remove the expected coincidence of unrelated onsets.
        let strength = |lag: usize| {
            corr(lag) + 0.5 * (corr(lag - 1) + corr(lag + 1))
                - 2.0 * chance * (1.0 - lag as f32 / ticks)
        };
        let mut best = 0.0;
        let mut period = 0.0;
        for lag in (FASTEST..=SLOWEST).rev() {
            if corr(lag) < corr(lag - 1) || corr(lag) < corr(lag + 1) {
                continue;
            }
            let mut score = 0.0;
            let mut weighted_period = 0.0;
            let mut weight = 0.0;
            for (multiple, importance) in [(1, 0.5), (2, 0.3), (3, 0.2)] {
                let center = lag * multiple;
                // Fractional periods can round to either side of a multiple.
                let radius = multiple / 2;
                let mut peak = center;
                for at in center - radius..=center + radius {
                    if corr(at) > corr(peak) {
                        peak = at;
                    }
                }
                let evidence = strength(peak);
                score += importance * evidence;
                if evidence > 0.0 {
                    let (left, mid, right) = (corr(peak - 1), corr(peak), corr(peak + 1));
                    let curvature = 2.0 * mid - left - right;
                    let offset = if curvature > 0.0 {
                        (0.5 * (right - left) / curvature).clamp(-0.5, 0.5)
                    } else {
                        0.0
                    };
                    // A lag measured across three beats gives a finer period.
                    weighted_period += evidence * (peak as f32 + offset);
                    weight += evidence * multiple as f32;
                }
            }
            // An alternating kick/snare often correlates most strongly every
            // two beats. In the overlapping DJ range, accept a supported
            // subdivision of a slow (<90 BPM) candidate. Require evidence
            // at the subdivision itself, even if its second multiple is loud.
            let octave = (period - 2.0 * lag as f32).abs() < 2.0;
            let octave_ratio = if period > 6000.0 / 90.0 { 0.37 } else { 0.83 };
            if strength(lag) > 0.07 * variance
                && score > 0.17 * variance
                && (score > best || (octave && score > octave_ratio * best))
            {
                best = score;
                period = weighted_period / weight;
            }
        }
        (best > 0.0).then(|| {
            TempoEstimate((60_000.0 / period.clamp(FASTEST as f32, SLOWEST as f32) + 0.5) as u16)
        })
    }
}

impl Analyzer for TempoDetector {
    fn process(&mut self, pcm: &[u8]) {
        let (frames, tail) = pcm.as_chunks::<FRAME_BYTES>();
        debug_assert!(tail.is_empty(), "analysis requires complete stereo frames");
        let mut samples = frames
            .iter()
            .map(|&[a, b, c, d]| [i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])]);
        while self.transient.anchor.is_none() {
            let Some(next) = samples.next() else { return };
            self.push_frame(next);
        }
        // The fixed anchor needs no further work while estimating tempo.
        for frame in samples {
            self.pulse.push_frame(frame);
        }
    }

    fn finish(&mut self) {
        self.transient.finish();
        // The final partial 10 ms bin is too short for a comparable onset.
        self.pulse.estimate = self.pulse.score();
    }
}

#[cfg(test)]
mod tests {
    use super::PulseDetector;

    #[test]
    fn one_filter_pair_matches_duplicating_the_signal_into_stereo() {
        for (rate, frames) in [(44_100, 441), (48_000, 480)] {
            let mut mono = PulseDetector::mono(rate).expect("supported rate");
            let mut stereo = PulseDetector::new(rate).expect("supported rate");
            // Alternating full-scale impulses every 500 ms exercise both
            // polarities across six seconds, the first scoring interval.
            for tick in 0..600 {
                for frame in 0..frames {
                    let x = match (tick % 100, frame) {
                        (0, 0..32) => i16::MIN,
                        (50, 0..32) => i16::MAX,
                        _ => 0,
                    };
                    mono.push_frame([x]);
                    stereo.push_frame([x; 2]);
                }
                assert_eq!(mono.history, stereo.history);
            }
            assert_eq!(mono.correlation, stereo.correlation);
            assert_eq!(mono.estimate(), stereo.estimate());
            assert!(mono.estimate().is_some());
        }
    }
}
