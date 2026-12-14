//! Single-delay feedback filters. For a fixed delay of N frames, write
//! D for the operation of looking back N frames. The feedback coefficient
//! g must satisfy |g| < 1 so each round trip loses amplitude.
//!
//! See M. R. Schroeder, [Natural Sounding Artificial Reverberation](https://aes.org/publications/elibrary/elibrary-page/?id=849),
//! JAES 10(3), 1962, pp. 219-223, Fig. 2.

use crate::DelayLine;

/// A feedback comb with a wet-only output. Add the dry signal at the mixer.
#[derive(Debug)]
pub struct CombFilter<'a> {
    line: DelayLine<'a>,
    gain: f32,
}

impl<'a> CombFilter<'a> {
    /// Use the whole slice for one echo interval. Reject empty storage and
    /// any gain outside the open interval (-1, 1), including NaN.
    #[must_use]
    pub fn new(storage: &'a mut [f32], gain: f32) -> Option<Self> {
        if !gain.is_finite() || gain.abs() >= 1.0 {
            return None;
        }
        Some(Self {
            line: DelayLine::new(storage)?,
            gain,
        })
    }

    /// Return one delayed sample and feed a scaled copy back into the line.
    #[inline]
    pub fn tick(&mut self, input: f32) -> f32 {
        // If v = x + g*y and y = D*v, then y = D*x + g*D*y.
        // An impulse therefore returns at N, 2N, 3N with gains 1, g, g^2.
        let delayed = self.line.read(self.line.capacity());
        self.line.write(input + self.gain * delayed);
        delayed
    }

    /// Silence the tail without changing the gain.
    pub fn clear(&mut self) {
        self.line.clear();
    }
}

/// A Schroeder allpass. A fixed integer delay disperses a transient in
/// time while preserving the magnitude of every sinusoid in steady state.
#[derive(Debug)]
pub struct AllpassFilter<'a> {
    line: DelayLine<'a>,
    gain: f32,
}

impl<'a> AllpassFilter<'a> {
    /// Borrow a nonempty slice and clear it. Return `None` unless the
    /// feedback gain is strictly between -1 and 1.
    #[must_use]
    pub fn new(storage: &'a mut [f32], gain: f32) -> Option<Self> {
        if !gain.is_finite() || gain.abs() >= 1.0 {
            return None;
        }
        Some(Self {
            line: DelayLine::new(storage)?,
            gain,
        })
    }

    /// Tap the internal signal without advancing, e.g. for stereo returns.
    #[must_use]
    #[inline]
    pub fn line(&self) -> &DelayLine<'a> {
        &self.line
    }

    /// Process one sample using the entire line for the delay.
    #[inline]
    pub fn tick(&mut self, input: f32) -> f32 {
        self.tick_at(input, self.line.capacity())
    }

    /// Use an integer tap with the circular offsets of [`DelayLine::read`].
    #[inline]
    pub fn tick_at(&mut self, input: f32, frames: usize) -> f32 {
        self.tick_with(input, |line| line.read(frames))
    }

    /// Use [`DelayLine::read_frac`] for a moving tap. Interpolation introduces
    /// loss and modulation shifts pitch, so this mode is only approximately allpass.
    #[inline]
    pub fn tick_frac(&mut self, input: f32, frames: f32) -> f32 {
        self.tick_with(input, |line| line.read_frac(frames))
    }

    /// Read the feedback tap with a custom interpolator, then advance once.
    /// The caller controls the tap's gain and phase. Keep the loop gain
    /// below unity when an interpolator can amplify the delayed signal.
    #[inline]
    pub fn tick_with(&mut self, input: f32, tap: impl FnOnce(&DelayLine<'_>) -> f32) -> f32 {
        let delayed = tap(&self.line);

        // Let d = D*v. Solving v = x + g*d gives v = x/(1-g*D).
        // Subtract g*v from d to get y/x = (D-g)/(1-g*D). For a pure
        // delay |D| = 1, both squared magnitudes are 1 + g^2 - 2g*Re(D).
        let v = input + self.gain * delayed;
        self.line.write(v);
        delayed - self.gain * v
    }

    /// Silence the tail without changing the gain.
    pub fn clear(&mut self) {
        self.line.clear();
    }
}
