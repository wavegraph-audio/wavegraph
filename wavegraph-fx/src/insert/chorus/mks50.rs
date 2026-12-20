//! Wet-path approximation of the two MN3009 circuits on page 11 of the MKS-50 service notes.
//!
//! The shared one-pole filter in `Chorus::write` models the dominant
//! input pole (R54/C43 plus loading, estimated at 872 Hz). Two biquad
//! designs approximate the remaining input and reconstruction networks
//! at the FM-1 clock. Only the reconstruction stage needs separate left
//! and right memories because the signals diverge at the delay taps.

#[derive(Clone, Copy, Debug, Default)]
struct LowPass {
    b0: f32,
    a1: f32,
    a2: f32,
}

impl LowPass {
    fn new(hz: f32, q: f32, period: f32) -> Self {
        // Start with the normalized analog low-pass H(s) = 1/(s^2 + s/Q + 1),
        // where Q = q controls damping. See Robert Bristow-Johnson's
        // Audio EQ Cookbook, LPF and bilinear transform derivation.
        // https://www.w3.org/TR/audio-eq-cookbook/
        //
        // At f = hz and sample period T, f*T is cycles per frame.
        // Prewarp with k = tan(pi*f*T) so the digital filter matches
        // the prototype at f. Keep f*T away from DC and the tangent's
        // singularity at Nyquist (0.5) when the sample rate changes.
        let k = crate::prewarp(core::f32::consts::PI * (hz * period).clamp(0.00001, 0.45));
        let k2 = k * k;

        // Write r for a one-frame delay. Substituting s = (1-r)/(k*(1+r))
        // and multiplying top and bottom by k^2*(1+r)^2 gives
        //
        //   H = k^2*(1 + 2r + r^2) /
        //       ((1-r)^2 + (k/Q)*(1-r^2) + k^2*(1+r)^2).
        //
        // Divide by the constant denominator term so the current output
        // has coefficient one. The numerator weights are b0, 2*b0, b0.
        let norm = 1.0 / (1.0 + k / q + k2);
        Self {
            b0: k2 * norm,
            a1: 2.0 * (k2 - 1.0) * norm,
            a2: (1.0 - k / q + k2) * norm,
        }
    }

    #[inline]
    fn sample(self, memory: &mut [f32; 2], x: f32) -> f32 {
        // This frame contributes b0*x now, 2*b0*x - a1*y next frame,
        // and b0*x - a2*y two frames from now. In transposed direct
        // form II, memory[0] holds everything owed now and memory[1]
        // holds the older contribution still due next frame.
        let feed = self.b0 * x;
        let y = feed + memory[0];
        *memory = [2.0 * feed - self.a1 * y + memory[1], feed - self.a2 * y];

        // Roundoff can keep a silent filter cycling on subnormal values.
        // Settle both delays together far below one Q23 count so even
        // the scalar renderer eventually reaches exact rest.
        if x == 0.0 && memory[0].abs() < 1e-17 && memory[1].abs() < 1e-17 {
            *memory = [0.0; 2];
        }
        y
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct WetPath {
    input: LowPass,
    output: LowPass,
    pre: [f32; 2],
    post: [[f32; 2]; 2],
}

impl WetPath {
    pub(super) fn new(period: f32) -> Self {
        // These (frequency in Hz, Q) pairs are WaveGraph approximations.
        // The broad input roll-off limits what enters the delay. The
        // higher Q on return gives a peak before the final roll-off.
        Self {
            input: LowPass::new(9950.0, 0.565, period),
            output: LowPass::new(9000.0, 1.865, period),
            ..Self::default()
        }
    }

    #[inline]
    pub(super) fn write(&mut self, sample: f32) -> f32 {
        self.input.sample(&mut self.pre, sample)
    }

    #[inline]
    pub(super) fn reconstruct(&mut self, left: f32, right: f32) -> [f32; 2] {
        [
            self.output.sample(&mut self.post[0], left),
            self.output.sample(&mut self.post[1], right),
        ]
    }

    pub(super) fn silent(&self) -> bool {
        self.pre == [0.0; 2] && self.post == [[0.0; 2]; 2]
    }
}

// Eokuwwy measured Alpha Juno LFO periods between peaks in recorded
// audio (June 2021). Retain selected rates in millihertz so the slow
// end still has useful resolution. See the link on Chorus::mks50.
pub(super) fn rate(value: u8) -> f32 {
    const RATES: [(u8, u16); 14] = [
        (0, 8),
        (16, 19),
        (32, 53),
        (48, 128),
        (54, 169),
        (64, 315),
        (72, 481),
        (80, 781),
        (88, 1183),
        (92, 1449),
        (96, 1923),
        (104, 2857),
        (112, 4878),
        (120, 7353),
    ];

    // Between neighboring panel settings a and b, travel the same fraction
    // (value - a)/(b - a) of the way between their measured rates. Only
    // the interpolated result needs converting from millihertz to hertz.
    let mut last = RATES[0];
    for next in RATES.into_iter().skip(1).chain([(127, 10101)]) {
        if value <= next.0 {
            let part =
                f32::from(value.saturating_sub(last.0)) / f32::from(next.0.saturating_sub(last.0));
            return (f32::from(last.1) + part * f32::from(next.1.saturating_sub(last.1))) / 1000.0;
        }
        last = next;
    }
    10.101
}
