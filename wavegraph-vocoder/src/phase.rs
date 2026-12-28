//! Identity phase locking, following Laroche and Dolson, "Improved
//! Phase Vocoder Time-Scale Modification of Audio" (1999), p. 329,
//! <https://doi.org/10.1109/89.759041>. Both channels share the peak
//! regions and rotations. This preserves their phase differences even
//! when the input cancels completely in a mono sum.
use super::{BINS, HALF, Input, MARGIN, MAX_HOP, N};
use crate::{Complex32, PackedRealFft, PhaseMath, Stereo, rounded};
use core::f32::consts::FRAC_1_PI;

const ZERO: Complex32 = Complex32::new(0., 0.);

// All indices and accumulated advances fit in 16 bits.
#[inline(always)]
pub(super) fn small(x: usize) -> f32 {
    f32::from(u16::try_from(x).expect("window index"))
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Edge {
    None,
    Click,
    Extended,
}

// Adjacent windows overlap by about 75%. Keep the first unchecked
// source frame and the mean absolute slope immediately before it. A
// candidate stays unchecked until its last overlapping window passes.
pub(super) struct Scan {
    next: Option<u32>,
    mean: u32,
}

impl Scan {
    pub(super) const EMPTY: Self = Self {
        next: None,
        mean: 0,
    };

    /// Place a sharp edge at the same synthesis sample in every containing
    /// window. A separate cursor for each channel would smear the stereo image.
    pub(super) fn align(
        &mut self,
        input: &Input<'_>,
        source: i32,
        step: i32,
        residue: u16,
    ) -> (i32, Edge) {
        // Let x measure source frames from the integer part of the needle.
        // The FIR reads synthesis position 32 + r at the needle fraction f.
        // Playback consumes source/step source frames per synthesis sample.
        // A source edge x therefore belongs at 32 + r + (x - f)*step/source.
        // Subtract that position from x to get the analysis window's start.
        #[allow(
            clippy::cast_precision_loss,
            reason = "Only local Q16 fractions and steps < 81,000 are converted."
        )]
        let (f, pad, ratio) = (
            f32::from(input.fraction) / 65536.,
            32. + f32::from(residue) / 65536.,
            step as f32 / source as f32,
        );
        // Position the center of an unanchored window on the time map.
        // Search the union of that window and the requested output span.
        // Otherwise a compressed edge just outside one could sound twice.
        let half = small(HALF);
        let nominal = f + (half - pad) / ratio - half;
        // The upper endpoint is the larger of the last nominal and
        // time-scaled source coordinates. Round out by at least four
        // samples to match the alignment tolerance below.
        let extent = small(N + 5);
        let limit = rounded((nominal + extent).max(f + (extent - pad) / ratio));
        // Always inspect 256 preceding frames, independently of hop
        // length. Reserve the preceding sample for the first difference.
        let margin = i32::try_from(MARGIN).expect("small margin");
        let end = usize::try_from(limit + 256)
            .expect("positive span")
            .min(input.pcm.len() - MARGIN + 256);
        let from = self.next.and_then(|frame| {
            let start = i64::from(frame) - i64::from(input.frame) + 256;
            usize::try_from(start).ok().filter(|&i| i >= 64 && i <= end)
        });
        let mut mean = if from.is_some() { self.mean } else { 0 };
        let begin = from.unwrap_or(0);
        let mut last = input.pcm[MARGIN - 257 + begin];
        // At least 64 samples of history establish the mean difference. A slope
        // jump over 12x the running mean and a PCM16 noise floor of 384
        // counts is a candidate. Ignore the release until this window ends.
        let samples = &input.pcm[MARGIN - 256..];
        for (j, &now) in samples[begin..end].iter().enumerate() {
            let i = begin + j;
            // Store 64 times the mean. The test delta > 12 * mean/64
            // reduces to 16 * delta > 3 * mean. With PCM16 differences
            // no larger than 65535, every product fits in u32.
            let delta = u32::from(now[0].abs_diff(last[0]).max(now[1].abs_diff(last[1])));
            if delta > 384 && 16 * delta > 3 * mean && i >= 64 {
                let x = small(i) - 256.;
                let target = pad + (x - f) * ratio;
                if (-4.0..small(N + 4)).contains(&target)
                    || (-4.0..small(N + 4)).contains(&(x - nominal))
                {
                    // A short click returns near baseline within 0.25 ms.
                    // A longer pulse can swamp even the lowest spectral bins.
                    let after = input.pcm[(MARGIN - 256 + i + 10).min(input.pcm.len() - 1)];
                    let residual = after[0].abs_diff(last[0]).max(after[1].abs_diff(last[1]));
                    let kind = if 4 * u32::from(residual) < delta {
                        Edge::Click
                    } else {
                        Edge::Extended
                    };
                    self.resume(input.frame, i, mean);
                    return (rounded(x - target).clamp(-margin, margin), kind);
                }
            }
            // m' = m + (delta - m)/64, scaled by 64 with nearest rounding.
            mean = mean + delta - ((mean + 32) >> 6);
            last = now;
        }
        self.resume(input.frame, end, mean);
        (rounded(nominal).clamp(-margin, margin), Edge::None)
    }

    fn resume(&mut self, frame: u32, i: usize, mean: u32) {
        self.next =
            u32::try_from(i64::from(frame) + i64::try_from(i).expect("small slot") - 256).ok();
        self.mean = mean;
    }
}

/// Two spectra and combined channel powers for one active hop.
/// Share this scratch between sequential streams of the same size.
pub struct Workspace {
    pair: [[Complex32; BINS]; 2],
    power: [f32; BINS],
}

// A periodic Hann w(i) = (1 - cos(2 pi i / N))/2 uses the real part
// of the FFT roots. Mirror at compile time to read both halves linearly.
// Evaluate once in flash so startup needs neither trigonometry nor a RAM table.
static HANN: [f32; N] = {
    let roots = wavegraph_fft::TwiddleTable::<f32, HALF>::new();
    let mut window = [1.; N];
    let mut i = 0;
    while i < HALF {
        window[i] = 0.5 * (1.0 - roots.as_slice()[i].re);
        if i != 0 {
            window[N - i] = window[i];
        }
        i += 1;
    }
    window
};

impl core::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Workspace")
            .field("bins", &BINS)
            .finish_non_exhaustive()
    }
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new()
    }
}

impl Workspace {
    /// Reserve all scratch in the caller's storage.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pair: [[ZERO; BINS]; 2],
            power: [0.; BINS],
        }
    }
    #[inline(always)]
    pub(super) fn hann(i: usize) -> f32 {
        HANN[i]
    }
    pub(super) fn forward<F: PackedRealFft + ?Sized>(
        &mut self,
        src: &[Stereo],
        fft: &mut F,
    ) -> Result<(), F::Error> {
        // The packed real FFT takes successive even and odd samples
        // in each complex slot. The last slot receives the Nyquist bin.
        let [left, right] = &mut self.pair;
        for (i, &[a, b]) in src.as_chunks::<2>().0.iter().enumerate() {
            let even = Self::hann(2 * i);
            let odd = Self::hann(2 * i + 1);
            left[i] = Complex32::new(f32::from(a[0]) * even, f32::from(b[0]) * odd);
            right[i] = Complex32::new(f32::from(a[1]) * even, f32::from(b[1]) * odd);
        }
        self.pair
            .iter_mut()
            .try_for_each(|bins| fft.forward_packed(bins))
    }
    pub(super) fn inverse<F: PackedRealFft + ?Sized>(
        &mut self,
        fft: &mut F,
    ) -> Result<(), F::Error> {
        self.pair
            .iter_mut()
            .try_for_each(|bins| fft.inverse_packed(bins))
    }
    #[inline(always)]
    pub(super) fn time(&self, i: usize) -> [f32; 2] {
        let [l, r] = [self.pair[0][i / 2], self.pair[1][i / 2]];
        if i & 1 == 0 {
            [l.re, r.re]
        } else {
            [l.im, r.im]
        }
    }
}

// Angles use half turns. Subtract the nearest whole turn to remove
// the ambiguity in the phase residual around the expected bin advance.
#[allow(
    clippy::cast_possible_truncation,
    reason = "Advance spans at most ten hops, each shorter than 1024 frames."
)]
#[inline(always)]
fn wrap(x: f32) -> f32 {
    let turns = (x * 0.5 + 0.5_f32.copysign(x)) as i16;
    x - 2.0 * f32::from(turns)
}

pub(super) struct Phases {
    previous: [Complex32; BINS],
    correction: [f32; BINS],
    right: [u32; BINS.div_ceil(32)],
    held_input: i16,
    held_output: usize,
    // Predict frequencies below sample_rate / 32 for both profiles.
    prediction: [f32; N / 32],
}

impl Phases {
    pub(super) const fn new() -> Self {
        Self {
            previous: [ZERO; BINS],
            correction: [0.; BINS],
            right: [0; BINS.div_ceil(32)],
            held_input: 0,
            held_output: 0,
            prediction: [0.; N / 32],
        }
    }

    pub(super) fn lock<M: PhaseMath>(
        &mut self,
        w: &mut Workspace,
        mut advance: Option<i16>,
        mut hop: usize,
        edge: Edge,
    ) {
        // Render a broad attack with its original phases, without erasing
        // the last clean observation. Once the pulse has passed, estimate
        // phase advance over the WHOLE gap. Bound the gap to about 45 ms
        // so a dense series of transients cannot suspend tracking forever.
        if let Some(delta) = advance {
            advance = Some(delta + self.held_input);
            hop += self.held_output;
            if edge == Edge::Extended && hop < 2048 {
                self.held_input += delta;
                self.held_output = hop;
                return;
            }
        } else {
            self.prediction.fill(0.);
        }
        self.held_input = 0;
        self.held_output = 0;
        let attack = edge != Edge::None;
        // Add powers, not waveforms. Interior bins compete with
        // zero-valued sentinels at the two real-only endpoints.
        let mut maximum = 0.0_f32;
        let mut sum = 0.0;
        for k in 1..HALF {
            let power = w.pair[0][k].norm_sqr() + w.pair[1][k].norm_sqr();
            w.power[k] = power;
            maximum = maximum.max(power);
            sum += power;
        }
        // In steady audio ignore peaks below -70 dB of the strongest.
        // During an attack rotate only established tones above the
        // broadband floor. A loud edge never resets the entire spectrum.
        let floor = if attack {
            sum * (6.0 / small(HALF - 1))
        } else {
            maximum * 1.0e-7
        };
        let mut start = 1;
        let mut peak = None;
        for k in 1..HALF {
            let p = w.power[k];
            if p > floor
                && p > w.power[k - 1]
                && p >= w.power[k + 1]
                && (!attack || self.previous[k].norm_sqr() > 0.05 * p)
            {
                if let Some(left) = peak {
                    let split = (left + k) / 2 + 1;
                    self.region::<M>(w, start..split, Some(left), advance, hop, attack);
                    start = split;
                }
                peak = Some(k);
            }
        }
        self.region::<M>(w, start..HALF, peak, advance, hop, attack);
    }

    fn region<M: PhaseMath>(
        &mut self,
        w: &mut Workspace,
        range: core::ops::Range<usize>,
        peak: Option<usize>,
        advance: Option<i16>,
        hop: usize,
        attack: bool,
    ) {
        // Pick the stronger previous channel as phase reference and
        // compare it to the SAME channel today. This needs only one
        // previous spectrum and one channel bit per bin.
        let phase = if let (Some(k), Some(delta)) = (peak, advance) {
            let old = self.previous[k];
            let ch = usize::from(self.right[k / 32] & (1 << (k % 32)) != 0);
            let a = f32::from(delta);
            let h = small(hop);
            if old == ZERO {
                0.
            } else if a == h {
                self.correction[k]
            } else {
                // The expected phase advance in A input samples is b*A
                // half turns with b = 2k/N. Unwrap just the deviation from
                // b*A. A peak within half a turn of its bin over A samples
                // then has measured frequency b + residual/A.
                let z = w.pair[ch][k] * old.conj();
                // Normalize signed zeros before a backend computes the
                // argument. Either branch agrees modulo a whole turn.
                let observed = M::atan2(z.im + 0., z.re + 0.) * FRAC_1_PI;
                // Over a long gap, even half a bin of frequency error
                // can exceed half a turn. For bass and low mids use the
                // last measured peak to select the nearest whole turn.
                // A regular hop is short enough to use the bin center.
                let center = small(k) / small(HALF);
                let b = if hop > MAX_HOP && k < self.prediction.len() && self.prediction[k] > 0. {
                    self.prediction[k]
                } else {
                    center
                };
                let frequency = b + wrap(observed - b * a) / a;
                if let Some(saved) = self.prediction.get_mut(k) {
                    *saved = frequency;
                }
                // Output advances H samples, so accumulate the difference
                // frequency*(H-A). One rotation is shared by the entire
                // region and inherited by a peak migrating to a nearby bin.
                wrap(self.correction[k] + frequency * (h - a))
            }
        } else {
            0.
        };
        let (sin, cos) = M::sin_cos_pi(phase);
        let rotor = Complex32::new(cos, sin);

        if peak == Some(1) {
            // A bass sinusoid centered at f bins leaks into DC. For a
            // Hann, W(x) is approximately sinc(x)/(1-x²). If a and b
            // are magnitudes at bins 1 and 2, b/a ~= f/(3-f), hence
            // W(f)/W(f-1) ~= (2a-b)/(a+4b). Adjacent signs alternate
            // at the window center. The conjugate doubles the real change.
            // A shared ratio preserves stereo and is bounded since a>0.
            let a = M::sqrt(w.power[1]);
            let b = M::sqrt(w.power[2]);
            let dc = 2. * (2. * a - b) / (a + 4. * b);
            for bins in &mut w.pair {
                bins[0].re += dc * (bins[1].re - (bins[1] * rotor).re);
            }
        }

        for k in range {
            let [l, r] = [w.pair[0][k], w.pair[1][k]];
            let mask = 1 << (k % 32);
            if r.norm_sqr() > l.norm_sqr() {
                self.right[k / 32] |= mask;
                self.previous[k] = r;
            } else {
                self.right[k / 32] &= !mask;
                self.previous[k] = l;
            }
            // A Hann's first zeros are two bins from the center. During
            // an attack leave the wider impulse spectrum phase aligned.
            if attack && peak.is_none_or(|p| p.abs_diff(k) > 2) {
                self.correction[k] = 0.;
            } else {
                self.correction[k] = phase;
                w.pair[0][k] = l * rotor;
                w.pair[1][k] = r * rotor;
            }
        }
    }
}
