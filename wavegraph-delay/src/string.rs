//! Plucked strings from a single recirculating delay.
//!
//! See Karplus and Strong, [Digital Synthesis of Plucked-String and Drum
//! Timbres](https://users.soe.ucsc.edu/~karplus/papers/digitar.pdf#page=3),
//! "Plucked-String Algorithm", p. 44. The tuning interpolation and adjustable
//! round-trip loss below extend the original two-point average.

use crate::DelayLine;

/// A Karplus-Strong resonator. Each trip around the string loses more
/// energy at high frequencies, so a bright attack settles into a pitched tone.
///
/// Supply the initial waveform with [`pluck`](Self::pluck) or drive a silent
/// string through [`tick`](Self::tick). The caller chooses the excitation,
/// pitch in samples, and feedback. No random generator or note policy is built in.
#[derive(Debug)]
pub struct KarplusStrong<'a> {
    line: DelayLine<'a>,
    gain: f32,
    fraction: f32,
    previous: f32,
    last_average: f32,
}

impl<'a> KarplusStrong<'a> {
    /// Prepare a silent string for a period of `sample_rate_hz / pitch_hz`
    /// samples. Only the first `floor(period - 0.5)` slots are used and cleared.
    ///
    /// Return `None` for a nonfinite period, fewer than two required slots,
    /// insufficient storage, or a gain outside `0..=1`. At unity gain the
    /// average still darkens the tone, but a DC component can persist.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "The range check selects finite positive delays and the slice bounds the integer part"
    )]
    pub fn new(storage: &'a mut [f32], period: f32, gain: f32) -> Option<Self> {
        // The two-point average is centered halfway between the samples.
        // Its half-frame delay plus at least two stored frames requires
        // a period of 2.5 or more. Split the rest into N frames and r.
        if !period.is_finite() || period < 2.5 || !(0.0..=1.0).contains(&gain) {
            return None;
        }
        let delay = period - 0.5;
        let n = delay as usize;
        Some(Self {
            line: DelayLine::new(storage.get_mut(..n)?)?,
            gain,
            fraction: delay - n as f32,
            previous: 0.0,
            last_average: 0.0,
        })
    }

    /// Replace the entire vibration, consuming one excitation sample per
    /// slot, oldest first. The next tick returns the first such sample.
    pub fn pluck(&mut self, mut excitation: impl FnMut() -> f32) {
        for _ in 0..self.line.capacity() {
            self.line.write(excitation());
        }

        // Join the end of the initial cycle to its beginning. Both filters
        // need their left neighbor on the first tick, even after a retrigger.
        self.previous = self.line.read(1);
        self.last_average = 0.5 * (self.previous + self.line.read(2));
    }

    /// Return the vibrating string and inject a new sample into the loop.
    /// Feed zero to let a pluck ring out.
    #[inline]
    pub fn tick(&mut self, input: f32) -> f32 {
        tick(
            &mut self.line,
            &mut self.previous,
            self.gain,
            input,
            |average| {
                // Weighting the preceding average by r adds roughly r frames of
                // delay for slow waves. Unlike changing the averaging weights, this
                // keeps the Nyquist zero at every pitch. It adds some treble loss,
                // and tuning is approximate as the period approaches a few samples.
                let tuned = average + self.fraction * (self.last_average - average);
                self.last_average = average;
                tuned
            },
        )
    }

    /// Silence the string, including the two filter memories.
    pub fn clear(&mut self) {
        self.line.clear();
        self.previous = 0.0;
        self.last_average = 0.0;
    }
}

/// A movable Karplus-Strong string with its own `N` slots. The default
/// average adds half a tick, giving a period of `N + 0.5`. Vary the
/// tick rate to bend a sounding string without moving its delay tap.
#[derive(Debug)]
pub struct FixedKarplusStrong<const N: usize> {
    samples: [f32; N],
    next: usize,
    gain: f32,
    weight: f32,
    previous: f32,
}

impl<const N: usize> FixedKarplusStrong<N> {
    /// Copy a cycle into a new string, oldest sample first. Replacing
    /// a voice with this value also resets its cursor and filter history.
    /// Return `None` for fewer than two samples or a gain outside 0..=1.
    #[must_use]
    pub fn pluck(cycle: &[f32; N], gain: f32) -> Option<Self> {
        Self::pluck_weighted(cycle, gain, 0.5)
    }

    /// Pluck with an adjustable two-tap loss filter. A weight of 0.5 gives
    /// the usual average. Smaller values retain more treble on short loops.
    /// The period at low frequencies is approximately `N + weight` ticks.
    /// Return `None` for an invalid [pluck](Self::pluck) or weight outside 0..=1.
    #[must_use]
    pub fn pluck_weighted(cycle: &[f32; N], gain: f32, weight: f32) -> Option<Self> {
        if N < 2 || !(0.0..=1.0).contains(&gain) || !(0.0..=1.0).contains(&weight) {
            return None;
        }

        // Wrap the left neighbor across the end of the initial cycle.
        Some(Self {
            samples: *cycle,
            next: 0,
            gain,
            weight,
            previous: *cycle.last()?,
        })
    }

    /// Return one string sample and inject `input` into the feedback loop.
    /// Feed zero to let the string ring.
    #[inline(always)]
    pub fn tick(&mut self, input: f32) -> f32 {
        // Borrow the ring only for this tick, keeping the cursor inline
        // between calls so moving the string cannot invalidate a reference.
        let mut line = DelayLine {
            samples: &mut self.samples,
            next: self.next,
        };

        // The tap is always one full trip back. That is exactly the slot
        // about to be overwritten, so no circular offset is needed.
        let sample = line.samples[line.next];

        // With weight a, the filter (1-a) + a exp(-jw) is approximately
        // 1 - jaw at low angular frequency w, a delay of a ticks. The
        // convex combination cannot increase the largest sample.
        let filtered = (1. - self.weight) * sample + self.weight * self.previous;
        self.previous = sample;
        line.write(input + self.gain * filtered);
        self.next = line.next;
        sample
    }
}

#[inline]
fn tick(
    line: &mut DelayLine<'_>,
    previous: &mut f32,
    gain: f32,
    input: f32,
    tune: impl FnOnce(f32) -> f32,
) -> f32 {
    // For delay N, average y[n-N] and y[n-N-1]. Adjacent samples of a
    // slow wave nearly agree, but alternating signs cancel at Nyquist.
    let sample = line.read(line.capacity());
    let average = (sample + *previous) * 0.5;
    *previous = sample;

    // Apply any extra fractional delay, lose energy on the return trip,
    // and inject the next drive sample before advancing the ring.
    line.write(input + gain * tune(average));
    sample
}
