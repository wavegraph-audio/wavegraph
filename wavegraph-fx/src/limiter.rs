//! Instantaneous sample-peak limiting for a mono or stereo bus.

/// A Q23 amplitude of 2^23 is 0 dBFS. The last positive PCM code is
/// one smaller. Leave that final rounding to the caller's PCM conversion.
pub(super) const FULL: f32 = 8_388_608.0;

/// A zero-lookahead limiter with an 80 ms release and a shared stereo gain.
///
/// Feed one finite mono sample or one stereo frame per tick, in floating-point
/// Q23 units. Boost or sum signals before limiting so peaks above full scale
/// reach the detector intact. The output stays in those same units. This
/// limits sample peaks only, without estimating peaks between samples.
///
/// A peak in either channel pulls both down immediately. Quiet frames then
/// restore the gain toward unity, including across block boundaries.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limiter {
    ceiling: f32,
    release: f32,
    gain: f32,
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Finite Q23 bus samples, a positive ceiling, and a nonzero sample rate."
)]
impl Limiter {
    /// Start at unity gain with a 0 dBFS ceiling. A zero rate returns `None`.
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        reason = "Audio rates fit exactly in f32."
    )]
    pub fn new(rate_hz: u32) -> Option<Self> {
        if rate_hz == 0 {
            return None;
        }
        // In one second the gap to unity decays by exp(-1000 / 80).
        // Take its rate_hz-th root for one frame. The fraction recovered
        // is 1 minus that root. expm1 retains precision near zero.
        let release = -libm::expm1f(-1000.0 / (80.0 * rate_hz as f32));
        Some(Self {
            ceiling: FULL,
            release,
            gain: 1.0,
        })
    }

    /// Set the ceiling in whole dBFS, clamped to -12 through 0.
    /// Preserve any gain reduction still releasing from earlier peaks.
    pub fn set_ceiling_db(&mut self, db: i8) {
        // A level of d dBFS means 20 log10(ceiling / FULL) = d.
        self.ceiling = FULL * libm::powf(10.0, f32::from(db.clamp(-12, 0)) / 20.0);
    }

    /// Forget past peaks on bypass, retaining the configured ceiling.
    pub fn reset(&mut self) {
        self.gain = 1.0;
    }

    /// Linear attenuation applied to the last frame, from zero to unity.
    #[must_use]
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    /// Limit one signed mono sample in Q23 units.
    #[must_use]
    #[inline(always)]
    pub fn process_sample(&mut self, sample: f32) -> f32 {
        // Recover a fixed fraction of the remaining gap before checking
        // this frame. A new peak can still override recovery immediately.
        let out = if self.gain == 1.0 {
            sample
        } else {
            self.gain += self.release * (1.0 - self.gain);
            sample * self.gain
        };
        // Solve |sample| * gain = ceiling only on overload, when the
        // denominator is nonzero. Return the exact rail on this sample.
        if out.abs() > self.ceiling {
            self.gain = self.ceiling / sample.abs();
            self.ceiling.copysign(out)
        } else {
            out
        }
    }

    /// Limit a left/right pair in Q23 units. Advance the envelope once
    /// per frame so mono and stereo have the same release time.
    #[must_use]
    #[inline]
    pub fn process_stereo(&mut self, frame: [f32; 2]) -> [f32; 2] {
        let peak = frame[0].abs().max(frame[1].abs());
        let _ = self.process_sample(peak);
        frame.map(|sample| self.apply_gain(sample))
    }

    /// Use the linked gain without advancing the detector again. Bound
    /// both outputs against rounding in the peak division and multiply.
    #[inline(always)]
    pub(super) fn apply_gain(&self, sample: f32) -> f32 {
        (sample * self.gain).clamp(-self.ceiling, self.ceiling)
    }
}
