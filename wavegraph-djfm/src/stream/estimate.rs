//! Analyze the mid signal of the stereo PCM16 queue. The source
//! clock determines both tempo and key, so pitch changes and USB jitter cannot
//! change the estimates. Start a fresh instance on each new source.
//!
//! The shared pulse detector needs only a 100 Hz envelope. To avoid retaining
//! a second copy of the PCM for an FFT, measure the energy at 36 note centers
//! with a bank of Goertzel filters. Fold the three octaves into the same
//! pitch classes scored by the desktop key detector.
//!
//! See Sysel and Rajmic (2012), [sections 3.1 and 3.2](https://doi.org/10.1186/1687-6180-2012-56).
//! Their correction for a non-integer frequency index changes only the phase.
//! We use the squared magnitude, which does not need that final rotation.

use wavegraph_media::{key::Key, tempo::PulseDetector};

const NOTES: usize = 36;
const WINDOW: usize = 384;
const STRIDE: usize = 32;

// Every table argument lies in [0, pi]. Starting at 1, each successive
// cosine term is the last times -x^2 / ((2k-1) * 2k). After x^20 / 20!
// the first omitted term is at most pi^22 / 22!, below 8e-11.
// Only the finished tables reach the firmware.
const fn cosine(x: f64) -> f64 {
    let mut term = 1.;
    let mut sum = 1.;
    let mut k = 2.;
    while k <= 20. {
        term *= -x * x / ((k - 1.) * k);
        sum += term;
        k += 2.;
    }
    sum
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Round finite table entries in [-2, 2] once. Indices stop at 383."
)]
const fn coefficients(rate: f64) -> [f32; NOTES] {
    // C2 is 33 semitones below A4. Each step multiplies its frequency
    // by 2^(1/12). One filter update advances STRIDE source frames,
    // so the phase increment w in radians is 2*pi*f*STRIDE/rate.
    let mut frequency = 65.406_391_325_149_66;
    let mut table = [0.; NOTES];
    let mut i = 0;
    while i < NOTES {
        let w = core::f64::consts::TAU * frequency * STRIDE as f64 / rate;
        table[i] = (2. * cosine(w)) as f32;
        frequency *= 1.059_463_094_359_295_3;
        i += 1;
    }
    table
}

const AT_44: [f32; NOTES] = coefficients(44_100.);
const AT_48: [f32; NOTES] = coefficients(48_000.);

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "All window indices fit exactly. Hann weights lie in [0, 1]."
)]
const HANN: [f32; WINDOW] = {
    // Taper both ends of each 256-279 ms block to limit leakage from
    // nearby notes. The symmetric Hann weight is (1 - cos(w*n)) / 2
    // with w = 2*pi/(WINDOW-1), so the endpoints both vanish.
    let mut table = [0.; WINDOW];
    let mut i = 0;
    while i < WINDOW / 2 {
        let phase = core::f64::consts::TAU * i as f64 / (WINDOW - 1) as f64;
        table[i] = (0.5 * (1. - cosine(phase))) as f32;
        table[WINDOW - 1 - i] = table[i];
        i += 1;
    }
    table
};

/// The only persistent state for one deck's analysis. Keep the sampling
/// clock and partly filled spectral window across decoder packet boundaries.
pub(super) struct Estimate {
    pulse: PulseDetector<1>,
    rate48: bool,
    started: bool,
    sum: i32,
    integral: i32,
    previous: i32,
    difference: i32,
    phase: usize,
    index: usize,
    energy: f32,
    filters: [[f32; 2]; NOTES],
    notes: [f32; 12],
    bass: [f32; 12],
    windows: u32,
    key: Option<Key>,
}

const _: () = assert!(size_of::<Estimate>() <= 2048);

impl Estimate {
    pub(super) const EMPTY: Self = Self::new(false);

    const fn new(rate48: bool) -> Self {
        Self {
            pulse: PulseDetector::mono(if rate48 { 48_000 } else { 44_100 })
                .expect("USB sample rate"),
            rate48,
            started: false,
            sum: 0,
            integral: 0,
            previous: 0,
            difference: 0,
            phase: 0,
            index: 0,
            energy: 0.,
            filters: [[0.; 2]; NOTES],
            notes: [0.; 12],
            bass: [0.; 12],
            windows: 0,
            key: None,
        }
    }

    /// The display and the catalog use hundredths of BPM. The detector
    /// reports tenths, so a nonzero result always ends with a zero.
    pub(super) fn bpm(&self) -> u32 {
        self.pulse
            .estimate()
            .map_or(0, |e| 10 * u32::from(e.tenths()))
    }

    pub(super) fn key(&self) -> &'static str {
        self.key.map_or("", Key::traditional)
    }

    /// Feed consecutive source samples without retaining a packet. Request
    /// only the fields missing from the catalog, fixed for the source.
    pub(super) fn push(&mut self, samples: &[i16], rate48: bool, [tempo, key]: [bool; 2]) {
        if !tempo && !key {
            return;
        }
        if rate48 != self.rate48 {
            *self = Self::new(rate48);
        }
        // Ignore leading silence using the same 192-unit floor as the
        // desktop attack detector. Including a long silent lead-in can
        // depress the expected coincidence of unrelated onsets enough
        // to give random noise an apparent pulse. Once started, retain
        // every sample so rests preserve the beat interval.
        let samples = if self.started {
            samples
        } else {
            let Some(first) = samples.iter().position(|s| s.unsigned_abs() >= 192) else {
                return;
            };
            self.started = true;
            &samples[first..]
        };
        // Decide once per packet. The tempo and key filters have independent
        // histories, so neither pass needs to branch on the other per sample.
        if tempo {
            for &sample in samples {
                self.pulse.push_frame([sample]);
            }
        }
        if !key {
            return;
        }

        // The filter bank requires 36 updates every 32 frames and the profile
        // scorer runs at most once per eight complete windows.
        let coefficients = if rate48 { &AT_48 } else { &AT_44 };
        for &sample in samples {
            // Adapt the two-stage decimator in wavegraph_media::key to
            // mono. Integrating twice and differencing twice every 32
            // samples gives two cascaded 32-point sums. This triangular
            // low-pass attenuates aliases but cannot remove all of them.
            self.sum = self.sum.wrapping_add(i32::from(sample));
            self.integral = self.integral.wrapping_add(self.sum);
            self.phase += 1;
            if self.phase < STRIDE {
                continue;
            }
            self.phase = 0;

            // Wrapping intermediate sums preserve the exact difference,
            // whose magnitude is bounded by 32^2 * 32768. Divide by
            // the DC gain 32^2 to return to PCM16 amplitude units.
            let delta = self.integral.wrapping_sub(self.previous);
            let value = delta.wrapping_sub(self.difference);
            self.previous = self.integral;
            self.difference = delta;
            let x =
                f32::from(i16::try_from(value >> 10).expect("weighted mean")) * HANN[self.index];
            self.energy += x * x;

            // For a note with coefficient c = 2*cos(w), the poles at
            // exp(+/-iw) give s[n] = x[n] + c*s[n-1] - s[n-2].
            // Reset the resonators after the finite window ends.
            for ([a, b], c) in self.filters.iter_mut().zip(coefficients) {
                let next = x + c * *a - *b;
                *b = *a;
                *a = next;
            }
            self.index += 1;
            if self.index == WINDOW {
                self.index = 0;
                self.vote(coefficients);
            }
        }
    }

    fn vote(&mut self, coefficients: &[f32; NOTES]) {
        // For the final states a and b, the spectral magnitude is
        // |a - exp(-iw)*b|. Squaring yields a^2 + b^2 - 2*cos(w)*a*b.
        // Reuse the filter state until we finish weighting this window.
        let mut peak = 0_f32;
        let mut total = 0.;
        for ([a, b], c) in self.filters.iter_mut().zip(coefficients) {
            let power = (*a * *a + *b * *b - c * *a * *b).max(0.);
            *a = power;
            total += power;
            peak = peak.max(power);
        }

        // For a centered sinusoid with amplitude A, Hann weighting
        // gives a peak near (A*N/4)^2 and energy near 3*N*A^2/16.
        // Thus peak/energy approaches N/3 = 128 for a pure tone and
        // averages about one per filter for white noise. Require 10%
        // of the pure-tone ratio and at least A=12 PCM units.
        let floor = total / 36.;
        if peak >= (12. * 96.) * (12. * 96.) && peak >= 12.8 * self.energy {
            // Subtract the mean noise floor and normalize by total power
            // to cap each window at one vote. Indices 0..12 cover the
            // bass octave C2-B2. Fold all octaves modulo 12 for harmony.
            for (note, [power, _]) in self.filters.iter().enumerate() {
                let weight = (*power - floor).max(0.) / total;
                self.notes[note % 12] += weight;
                if note < 12 {
                    self.bass[note] += weight;
                }
            }
            self.windows = self.windows.wrapping_add(1);
            if self.windows.is_multiple_of(8) {
                self.key = Key::from_chroma(&self.notes, &self.bass);
            }
        }
        self.energy = 0.;
        self.filters.fill([0.; 2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulse_period_uses_source_time_across_short_packets() {
        for (rate48, frames) in [(false, 441), (true, 480)] {
            let mut track = Estimate::EMPTY;
            let mut tempo_only = Estimate::EMPTY;
            let mut key_only = Estimate::EMPTY;
            // Rectangular diagnostic impulses every 50 ten-millisecond
            // ticks imply 60 / 0.5 = 120 BPM at either sample rate.
            for tick in 0..600 {
                assert_eq!(track.bpm(), 0);
                let mut packet = [0; 480];
                if tick % 50 == 0 {
                    packet[..32].fill(17_000);
                }
                for fragment in packet[..frames].chunks(63) {
                    track.push(fragment, rate48, [true; 2]);
                    tempo_only.push(fragment, rate48, [true, false]);
                    key_only.push(fragment, rate48, [false, true]);
                }
            }
            assert_eq!(track.bpm(), 12_000);
            assert_eq!(track.key(), "");
            // A catalog entry may supply just one field. The other pass
            // must produce the same result while the idle one stays fresh.
            assert_eq!(tempo_only.bpm(), track.bpm());
            assert_eq!(tempo_only.index, 0);
            assert_eq!(key_only.bpm(), 0);
            assert_eq!(key_only.index, track.index);
            assert_ne!(track.index, 0);
            assert_eq!(key_only.filters, track.filters);
        }
    }

    #[test]
    fn two_impulses_match_their_analytical_power_at_a4() {
        for (rate48, hz) in [(false, 44_100.), (true, 48_000.)] {
            // A sample of 16384 at the start of a decimation block
            // contributes 16384/32 = 512 to its weighted mean, and
            // zero thereafter. The first impulse opens the input gate
            // at Hann weight zero. Stop before the state is recycled.
            let mut track = Estimate::EMPTY;
            for i in 0..WINDOW - 1 {
                let mut block = [0; STRIDE];
                if matches!(i, 0 | 100 | 103) {
                    block[0] = 16_384;
                }
                track.push(&block, rate48, [true; 2]);
            }

            // The two nonzero samples are three steps apart. Their
            // Fourier sum has magnitude |x + y*exp(-3iw)|. Compare the
            // exact squared modulus to the 33rd semitone above C2.
            let w = core::f32::consts::TAU * 440. * 32. / hz;
            let x = 512. * HANN[100];
            let y = 512. * HANN[103];
            let expected = x * x + y * y + 2. * x * y * (3. * w).cos();
            let [a, b] = track.filters[33];
            let actual = a * a + b * b - 2. * w.cos() * a * b;
            assert!((actual - expected).abs() < 0.001 * expected);
        }
    }

    #[test]
    fn three_octaves_fold_into_the_shared_major_minor_profiles() {
        // Inject exact final bin states so a=2000 and b=0 contribute
        // equal power independently of tuning or window boundaries.
        for (third, label) in [(3, "Cm"), (4, "C")] {
            let mut track = Estimate::EMPTY;
            for _ in 0..8 {
                assert_eq!(track.key(), "");
                for i in [0, 12, 12 + third, 24 + 7] {
                    track.filters[i][0] = 2_000.;
                }
                track.energy = 125_000.;
                track.vote(&AT_44);
            }
            assert_eq!(track.key(), label);
        }
    }

    #[test]
    fn silence_and_broadband_noise_leave_both_estimates_blank() {
        for rate48 in [false, true] {
            let mut track = Estimate::EMPTY;
            let mut packet = [0; 512];
            let mut seed = 0_u32;
            for _ in 0..600 {
                track.push(&packet, rate48, [true; 2]);
            }
            assert_eq!((track.bpm(), track.key()), (0, ""));
            for _ in 0..1000 {
                for sample in &mut packet {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let [_, _, a, b] = seed.to_le_bytes();
                    *sample = i16::from_le_bytes([a, b]);
                }
                track.push(&packet, rate48, [true; 2]);
                assert_eq!((track.bpm(), track.key()), (0, ""));
            }
        }
    }
}
