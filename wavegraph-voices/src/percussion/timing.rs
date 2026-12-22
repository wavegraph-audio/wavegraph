//! Convert drum envelope times to per-frame gains and trigger intervals.

/// A percussion voice's sample rate, converted once from the graph clock.
#[derive(Clone, Copy, Debug)]
pub struct Clock(f32);

impl Clock {
    /// Use `numerator / denominator` frames per second. Reject a zero term.
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        reason = "DSP coefficients use single-precision Hz."
    )]
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        if numerator == 0 || denominator == 0 {
            return None;
        }
        Some(Self(numerator as f32 / denominator as f32))
    }

    /// Frames per second, including the fractional part of the hardware rate.
    #[must_use]
    pub fn hz(self) -> f32 {
        self.0
    }

    /// Per-frame amplitude multiplier for a nonnegative time constant in
    /// seconds. A zero time constant silences the envelope after one sample.
    #[must_use]
    pub fn decay(self, seconds: f32) -> f32 {
        // A capacitor's voltage a falls at da/dt = -a/tau, where tau is
        // the time constant in seconds. Sampling at Fs Hz, backward Euler
        // gives next - a = -next / (Fs*tau), so next/a = 1 - 1/(1 + Fs*tau).
        // Subtracting the lost fraction preserves f32 rounding across the tail.
        1.0 - 1.0 / (1.0 + self.0 * seconds)
    }

    /// Round a nonnegative interval to the nearest frame, with ties up.
    /// Even a sub-frame pulse needs one frame before the next trigger.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Round nonnegative durations and saturate at u32::MAX."
    )]
    pub fn frames(self, seconds: f32) -> u32 {
        ((self.0 * seconds + 0.5) as u32).max(1)
    }
}

/// Three repeats following the initial attack of a four-burst handclap.
///
/// The voice opens its envelope on the strike and calls [`Self::trigger`].
/// Call [`Self::next_frame`] starting on that same frame. For a spacing of
/// `s` frames it signals repeats at offsets `s`, `2*s`, and `3*s`. Rounding
/// the interval once keeps all three gaps equal at fractional sample rates.
#[derive(Clone, Copy, Debug)]
pub struct ClapBursts {
    spacing: u32,
    until_repeat: u32,
    remaining: u8,
}

impl ClapBursts {
    /// Start silent with the given time in seconds between attacks.
    #[must_use]
    pub fn new(clock: Clock, seconds: f32) -> Self {
        Self {
            spacing: clock.frames(seconds),
            until_repeat: 0,
            remaining: 0,
        }
    }

    /// Schedule the three repeats from this strike, replacing any still pending.
    pub fn trigger(&mut self) {
        self.remaining = 3;
        self.until_repeat = self.spacing;
    }

    /// True from the final attack onward, or before the first strike.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.remaining == 0
    }

    /// Advance one frame and report whether to reopen the direct envelope.
    #[inline]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Only positive counters decrement."
    )]
    pub fn next_frame(&mut self) -> bool {
        if self.is_finished() {
            return false;
        }

        // Test before decrementing so the strike itself counts as frame zero.
        // A repeat also consumes the first frame of the next interval.
        let due = self.until_repeat == 0;
        if due {
            self.remaining -= 1;
            self.until_repeat = self.spacing;
        }
        self.until_repeat -= 1;
        due
    }
}
