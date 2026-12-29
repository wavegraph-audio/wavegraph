//! Reconstruct both channels at the same fractional source position.
//! See Julius O. Smith III, *Physical Audio Signal Processing*,
//! [Windowed Sinc Interpolation](https://www.dsprelated.com/freebooks/pasp/Windowed_Sinc_Interpolation.html).
#![allow(
    clippy::arithmetic_side_effects,
    reason = "At most 64 taps, 65 phase rows, and 32 samples of delay."
)]

use wavegraph_fft::TwiddleTable;

// At equal rates the largest pitch step is round(65536 * 2^(2/12)).
// Frequencies above 65536/73562 = 0.891 of input Nyquist fold back.
// Converting 48 kHz to 44.1 kHz as well lowers the limit to 0.818.
// A 64-point bin spans 1/32 of Nyquist. The two cutoff bins leave
// at least 2.5 bins below each folding edge for the Blackman transition.
const MAX_EQUAL: i32 = 73_562;
static NORMAL: [[f32; 64]; 65] = bank(26);
static FAST: [[f32; 64]; 65] = bank(23);

#[allow(clippy::cast_precision_loss, reason = "d <= 2048 and bin <= 26.")]
const fn bank(bin: usize) -> [[f32; 64]; 65] {
    // The cutoff c = bin/32 is a fraction of input Nyquist. Distance d
    // is in 1/64 samples. A radius of 32 samples maps to half a turn,
    // so root d gives the window angle pi*d/2048 and root bin*d gives
    // the sinc angle pi*c*(d/64).
    const HALF: usize = 32 * 64;
    let roots = TwiddleTable::<f32, HALF>::new();
    let roots = roots.as_slice();
    let mut taps = [[0.; 64]; 65];
    let mut p = 0;
    while p <= 64 {
        let mut sum = 0.;
        let mut k = 0_usize;
        while k < 64 {
            // At distance t = d/64 the ideal response is sin(pi*c*t)/(pi*t),
            // with limit c at zero. Forward roots store negative sine.
            // Crossing each half turn reverses its sign.
            let d = (k * 64).abs_diff(31 * 64 + p);
            let tap = if d == 0 {
                bin as f32 / 32.
            } else if d == HALF {
                0.
            } else {
                let index = bin * d;
                let im = roots[index % HALF].im;
                let sin = if (index / HALF).is_multiple_of(2) {
                    -im
                } else {
                    im
                };
                let ideal = sin / (core::f32::consts::PI * (d as f32 / 64.));

                // Taper to zero at the support boundary. With x = cos(a),
                // 0.42 + 0.5*x + 0.08*cos(2a) factors as follows.
                let x = roots[d].re;
                ideal * (1. + x) * (0.34 + 0.16 * x)
            };
            taps[p][k] = tap;
            sum += tap;
            k += 1;
        }

        // Truncation changes the DC gain slightly at each phase. Restore
        // unity so a constant input stays constant between rows as well.
        k = 0;
        while k < 64 {
            taps[p][k] /= sum;
            k += 1;
        }
        p += 1;
    }
    taps
}

/// Sample at frame 31 + phase / 65536 in chronological stereo PCM16.
#[allow(
    clippy::cast_possible_truncation,
    reason = "Saturate FIR overshoot at the PCM16 rails."
)]
pub(super) fn interpolate_at_step(window: &[[i16; 2]; 64], phase: u16, step: i32) -> [i16; 2] {
    // At unity on the original sample grid, every requested frame
    // already exists. Preserve the entire bandwidth in this common case.
    if step == 65_536 && phase == 0 {
        return window[31];
    }

    // The top six bits select an interval. Blend the two surrounding
    // kernels with the remaining ten bits before the stereo dot product.
    let taps = if step <= MAX_EQUAL { &NORMAL } else { &FAST };
    let row = usize::from(phase >> 10);
    let fraction = f32::from(phase & 1023) / 1024.;
    let mut sum = [0.; 2];
    for (i, &[l, r]) in window.iter().enumerate() {
        let a = taps[row][i];
        let weight = a + fraction * (taps[row + 1][i] - a);
        sum[0] += f32::from(l) * weight;
        sum[1] += f32::from(r) * weight;
    }
    sum.map(|x| libm::roundf(x) as i16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dc_and_adjacent_stereo_impulses() {
        let dc = [i16::MIN, i16::MAX];
        for phase in (0..=u16::MAX).step_by(127) {
            for step in [MAX_EQUAL, 80_067] {
                assert_eq!(interpolate_at_step(&[dc; 64], phase, step), dc);
            }
        }
        let interpolate = |window, phase| interpolate_at_step(window, phase, MAX_EQUAL);
        let mut impulses = [[0; 2]; 64];
        impulses[31][0] = 16_000;
        impulses[32][1] = 16_000;
        assert_eq!(interpolate_at_step(&impulses, 0, 65_536), impulses[31]);
        let [l, r] = interpolate(&impulses, 0);
        assert!(l.abs_diff(13_000) <= 2);
        assert!(r < l);
        let middle = interpolate(&impulses, 32768);
        assert_eq!(middle[0], middle[1]);
        assert!(middle[0] > r && middle[0] < l);
        let end = interpolate(&impulses, u16::MAX);
        assert!(end[0].abs_diff(r) <= 1 && end[1].abs_diff(l) <= 1);
    }

    #[test]
    fn passband_preserves_stereo_phase_between_table_rows() {
        // A quarter-cycle per sample, starting at [1, 0] at tap 31.
        // Halfway between samples the channels should both reach 1/sqrt(2).
        let cycle = [[0, 16_000], [-16_000, 0], [0, -16_000], [16_000, 0]];
        let tone = core::array::from_fn(|i| cycle[i % 4]);
        for phase in [0, 12345, 32768, 54321, u16::MAX] {
            let angle = core::f32::consts::FRAC_PI_2 * f32::from(phase) / 65_536.;
            let (sin, cos) = libm::sincosf(angle);
            for step in [MAX_EQUAL, 80_067] {
                let [l, r] = interpolate_at_step(&tone, phase, step);
                assert!((f32::from(l) - 16_000. * cos).abs() < 4.);
                assert!((f32::from(r) - 16_000. * sin).abs() < 4.);
            }
        }
    }

    #[test]
    #[allow(clippy::cast_possible_truncation, reason = "Test tones peak at 24000.")]
    fn suppresses_frequencies_that_would_alias_at_two_semitones() {
        // Quadrature covers arbitrary phase. Sweep from the folding edge
        // to Nyquist. For -50 dB the squared magnitude must stay
        // below 24000^2 * 10^(-50/10) = 5760.
        for (step, edge) in [(MAX_EQUAL, 65_536. / 73_562.), (80_067, 65_536. / 80_067.)] {
            for point in 0..=32_u16 {
                let frequency = edge + f32::from(point) * (1. - edge) / 32.;
                let tone = core::array::from_fn(|i| {
                    let sample = f32::from(u16::try_from(i).expect("tap"));
                    let (sin, cos) = libm::sincosf(core::f32::consts::PI * frequency * sample);
                    [sin, cos].map(|x| (24_000. * x) as i16)
                });
                for phase in [0, 12345, 32768, 54321, u16::MAX] {
                    let [l, r] = interpolate_at_step(&tone, phase, step).map(f32::from);
                    assert!(l * l + r * r < 5760.);
                }
            }
        }
    }
}
