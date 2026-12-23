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
/// tick rate with [`resample`](Self::resample) to bend a sounding string
/// without moving its delay tap.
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

    /// Give this string a variable playback clock. Use `stretch = 1.0` for
    /// the nominal pitch, or a ratio such as 1.002 to tune it 0.2% sharp.
    /// Return `None` unless the period is positive and a frame at Nyquist
    /// advances at most one buffer length or 2^23 ticks, whichever is smaller.
    /// The first [sample](ResampledString::sample) starts at the next tick.
    // Keep the conversion at the pluck site. An out-of-line move on
    // pi32v2 copies the entire feedback buffer through a stack temporary.
    #[inline(always)]
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        reason = "The low-frequency period is an approximation in f32."
    )]
    pub fn resample(self, stretch: f32) -> Option<ResampledString<N>> {
        // The loss filter adds about 'weight' ticks to the N stored
        // samples at low frequencies. For a given input pitch, clocking
        // this period 'stretch' times faster raises the pitch by that ratio.
        let ticks_per_cycle = (N as f32 + self.weight) * stretch;

        // A pitch can advance at most half a cycle per frame. Constrain
        // the period here, once per pick, so the audio loop never needs
        // to clamp a string's step. Leave room for fractional carry below
        // 2^24, where subtracting one from an f32 can stop making progress.
        let limit = 2. * N.min(1 << 23) as f32;
        if !(ticks_per_cycle > 0. && ticks_per_cycle <= limit) {
            return None;
        }

        // Start two ticks behind. The first read fills both interpolation
        // slots from the running string and lands on the first sample.
        Some(ResampledString {
            string: self,
            ticks_per_cycle,
            last: 0.,
            next: 0.,
            phase: 2.,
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

/// A fundamental frequency in cycles per output frame. Strings sharing a
/// pitch can share the range check even when their loop lengths differ.
#[derive(Clone, Copy, Debug, Default)]
pub struct StringPitch(f32);

impl StringPitch {
    /// For f Hz at sample rate F, pass f / F. Limit forward motion to
    /// Nyquist (half a cycle per frame). Negative values and NaN hold
    /// the current position.
    #[must_use]
    #[inline]
    #[allow(
        clippy::manual_clamp,
        reason = "max maps a NaN pitch to a hold. clamp would leave the phase NaN."
    )]
    pub fn from_cycles(cycles: f32) -> Self {
        Self(cycles.max(0.).min(0.5))
    }
}

/// A plucked [`FixedKarplusStrong`] read at a continuously variable pitch.
///
/// The feedback loop runs on its own clock. Linear interpolation between
/// two ticks changes only the output, so bends preserve the vibration and
/// do not add a resampling filter to the feedback path. The caller is
/// responsible for suppressing partials above the output Nyquist frequency.
#[derive(Debug)]
pub struct ResampledString<const N: usize> {
    string: FixedKarplusStrong<N>,
    ticks_per_cycle: f32,
    last: f32,
    next: f32,
    phase: f32,
}

impl<const N: usize> ResampledString<N> {
    /// Reserve a silent string in a voice bank until the first pick.
    /// Return `None` for fewer than two slots.
    #[must_use]
    pub fn silent() -> Option<Self> {
        // A stationary, empty loop needs neither filter history nor a
        // lookahead tick. An all-zero state also lets the compiler clear
        // several adjacent strings together.
        Some(Self {
            string: FixedKarplusStrong::pluck_weighted(&[0.; N], 0., 0.)?,
            ticks_per_cycle: 0.,
            last: 0.,
            next: 0.,
            phase: 0.,
        })
    }

    /// Read the current sample, then use `pitch` for the interval
    /// leading up to the next read.
    // The pi32v2 size optimizer otherwise outlines the two equal-length
    // bands of a Guitar voice, adding two calls per active key per frame.
    #[inline(always)]
    pub fn sample(&mut self, pitch: StringPitch) -> f32 {
        // Advance the feedback once for every whole tick crossed since
        // the previous output. A skipped tick would change the decay.
        while self.phase >= 1. {
            self.phase -= 1.;
            self.last = self.next;
            self.next = self.string.tick(0.);
        }

        // Phase now lies in [0, 1). Interpolate at that fraction of
        // the interval from the last string tick to its successor.
        let out = self.last + (self.next - self.last) * self.phase;

        // P ticks per cycle at f / F cycles per frame gives P*f/F ticks
        // per frame. Retain the fraction for the next interpolation.
        self.phase += self.ticks_per_cycle * pitch.0;
        out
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
