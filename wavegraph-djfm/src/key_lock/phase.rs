//! Identity phase locking, following Laroche and Dolson, "Improved
//! Phase Vocoder Time-Scale Modification of Audio" (1999), p. 329,
//! https://doi.org/10.1109/89.759041. Both channels share the peak
//! regions and rotations. This preserves their phase differences even
//! when the input cancels completely in a mono sum.
use super::{
    BINS, HALF, Input, MARGIN, N, Pair,
    fft::{Complex32, Fft},
    rounded,
};
use core::f32::consts::FRAC_1_PI;
use pi32v2::copex;

const ZERO: Complex32 = Complex32::new(0., 0.);

// All indices and advances are less than three windows long.
#[inline(always)]
fn small(x: usize) -> f32 {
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
        input: &Input,
        source: i32,
        step: i32,
        residue: i32,
    ) -> (i32, Edge) {
        // Let x measure source frames from the integer part of the needle.
        // The FIR reads synthesis position 32 + r at the needle fraction f.
        // Playback consumes source/step source frames per synthesis sample.
        // A source edge x therefore belongs at 32 + r + (x - f)*step/source.
        // Subtract that position from x to get the analysis window's start.
        #[allow(
            clippy::cast_precision_loss,
            reason = "Only local Q16 fractions and steps < 81000 are converted."
        )]
        let (f, pad, ratio) = (
            input.fraction as f32 / 65536.,
            32. + residue as f32 / 65536.,
            step as f32 / source as f32,
        );
        // Position the center of an unanchored window on the time map.
        // Search the union of that window and the requested output span.
        // Otherwise a compressed edge just outside one could sound twice.
        let nominal = f + (512. - pad) / ratio - 512.;
        // The upper endpoint is the larger of the last nominal and
        // time-scaled source coordinates. Round out by at least four
        // samples to match the alignment tolerance below.
        let limit = rounded((nominal + 1029.).max(f + (1029. - pad) / ratio));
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
        for (i, &now) in (begin..end).zip(&samples[begin..end]) {
            // Store 64 times the mean. The test delta > 12 * mean/64
            // reduces to 16 * delta > 3 * mean. With PCM16 differences
            // no larger than 65535, every product fits in u32.
            let delta = u32::from(now[0].abs_diff(last[0]).max(now[1].abs_diff(last[1])));
            if delta > 384 && 16 * delta > 3 * mean && i >= 64 {
                let x = small(i) - 256.;
                let target = pad + (x - f) * ratio;
                if (-4.0..1028.0).contains(&target) || (-4.0..1028.0).contains(&(x - nominal)) {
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
                    return (rounded(x - target).clamp(-320, 320), kind);
                }
            }
            // m' = m + (delta - m)/64, scaled by 64 with nearest rounding.
            mean = mean + delta - ((mean + 32) >> 6);
            last = now;
        }
        self.resume(input.frame, end, mean);
        (rounded(nominal).clamp(-320, 320), Edge::None)
    }

    fn resume(&mut self, frame: u32, i: usize, mean: u32) {
        self.next =
            u32::try_from(i64::from(frame) + i64::try_from(i).expect("small slot") - 256).ok();
        self.mean = mean;
    }
}

pub(super) struct Workspace {
    pub(super) timings: [u16; 4],
    pair: [[Complex32; BINS]; 2],
    power: [f32; BINS],
}

// A periodic Hann w(i) = (1 - cos(2 pi i / N))/2 uses the real part
// of the FFT roots. Mirror at compile time to read both halves linearly.
// Evaluate once in flash so startup needs neither COPEX nor a RAM table.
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

impl Workspace {
    pub(super) const fn new() -> Self {
        Self {
            pair: [[ZERO; BINS]; 2],
            timings: [0; 4],
            power: [0.; BINS],
        }
    }
    #[inline(always)]
    pub(super) fn hann(i: usize) -> f32 {
        HANN[i]
    }
    pub(super) fn forward(&mut self, src: &[Pair], fft: &mut Fft) -> bool {
        // The packed real FFT takes successive even and odd samples
        // in each complex slot. The last slot receives the Nyquist bin.
        let [left, right] = &mut self.pair;
        for (i, &[a, b]) in src.as_chunks::<2>().0.iter().enumerate() {
            let even = Self::hann(2 * i);
            let odd = Self::hann(2 * i + 1);
            left[i] = Complex32::new(f32::from(a[0]) * even, f32::from(b[0]) * odd);
            right[i] = Complex32::new(f32::from(a[1]) * even, f32::from(b[1]) * odd);
        }
        self.pair.iter_mut().all(|bins| fft.forward(bins))
    }
    pub(super) fn inverse(&mut self, fft: &mut Fft) -> bool {
        self.pair.iter_mut().all(|bins| fft.inverse(bins))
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
    reason = "Even eight hops of 511 samples at Nyquist span fewer than 2048 turns."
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
    prediction: [f32; 32],
}

impl Phases {
    pub(super) const fn new() -> Self {
        Self {
            previous: [ZERO; BINS],
            correction: [0.; BINS],
            right: [0; BINS.div_ceil(32)],
            held_input: 0,
            held_output: 0,
            prediction: [0.; 32],
        }
    }

    pub(super) fn lock(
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
            sum * (6.0 / 511.0)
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
                    self.region(w, start..split, Some(left), advance, hop, attack);
                    start = split;
                }
                peak = Some(k);
            }
        }
        self.region(w, start..HALF, peak, advance, hop, attack);
    }

    fn region(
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
                // Hardware forward lanes are integer multiples of 1/4.
                // Their finite products are zero or normal, so the
                // bounded COPEX path suffices. Normalize signed zeros
                // because either branch of the argument gives the same
                // phase modulo one whole turn.
                let observed = copex::atan2(z.im + 0., z.re + 0.) * FRAC_1_PI;
                // Over a long gap, even half a bin of frequency error
                // can exceed half a turn. For bass and low mids use the
                // last measured peak to select the nearest whole turn.
                // A regular hop is short enough to use the bin center.
                let center = small(k) / 512.0;
                let b = if hop > 313 && k < self.prediction.len() && self.prediction[k] > 0. {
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
        let (sin, cos) = copex::sin_cos_pi(phase);
        let rotor = Complex32::new(cos, sin);

        if peak == Some(1) {
            // A bass sinusoid centered at f bins leaks into DC. For a
            // Hann, W(x) is approximately sinc(x)/(1-x²). If a and b
            // are magnitudes at bins 1 and 2, b/a ~= f/(3-f), hence
            // W(f)/W(f-1) ~= (2a-b)/(a+4b). Adjacent signs alternate
            // at the window center. The conjugate doubles the real change.
            // A shared ratio preserves stereo and is bounded since a>0.
            let a = copex::sqrt(w.power[1]);
            let b = copex::sqrt(w.power[2]);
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
