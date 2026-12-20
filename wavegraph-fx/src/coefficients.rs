//! FM-1 coefficient calculations. The processor has single-precision hardware.
//! Both exp2f and tanf would pull double-precision software into flash.

use core::f32::consts::{FRAC_PI_2, FRAC_PI_4};

/// Each octave doubles a frequency or gain. Reuse the master's single-precision
/// power function for 2^octaves, with exponents from -7/8 through 5.
pub(super) fn octave_ratio(octaves: f32) -> f32 {
    libm::powf(2.0, octaves)
}

/// Prewarp a cutoff with tan(x), where x = pi * cutoff / sample rate in radians.
/// The chorus and pattern filter limit x to [0, 0.45 * pi]. Folding at pi/4
/// lets us evaluate Lambert's continued fraction on a short interval.
/// See NIST DLMF 4.25.1, <https://dlmf.nist.gov/4.25.E1>.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Cutoffs below Nyquist keep the denominators bounded away from zero"
)]
pub(super) fn prewarp(x: f32) -> f32 {
    // For x above pi/4 use tan(x) = 1/tan(pi/2 - x). The two floats
    // in the subtraction are within a factor of two, so it is exact.
    // Restore the residual pi/2 - f32(pi/2) before rounding the complement.
    let invert = x > FRAC_PI_4;
    let y = if invert {
        (FRAC_PI_2 - x) - 4.371_139e-8
    } else {
        x
    };

    // Lambert gives tan(y) = y/d1, with dj = j - q/d(j+2) for odd j
    // and q = y^2 < 0.62. Working back from any finite tail gives
    // dj > j - 1 for j >= 3, hence d1 > 0.69. Ending at d11 = 11
    // omits at most 0.62/12 there. Each step from dj to d(j-2) scales
    // that error by at most 0.62/(j-1)^2 since |1/a - 1/b| = |a-b|/(ab).
    // Thus the d1 error before rounding is bounded by
    // (0.62/12) * 0.62^5 / (10*8*6*4*2)^2 < 3.3e-10.
    let q = y * y;
    let d = 1.0 - q / (3.0 - q / (5.0 - q / (7.0 - q / (9.0 - q / 11.0))));

    // Invert by swapping operands. The minimum complement is about
    // 0.05 * pi, and the direct branch also works at DC.
    if invert { d / y } else { y / d }
}

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Bounded control and normalized frequency sweeps"
)]
mod tests {
    use super::{octave_ratio, prewarp};
    use core::f32::consts::PI;

    #[test]
    fn every_master_ratio_and_filter_depth_tracks_exp2f() {
        for ratio_x2 in 2..=16_u8 {
            let slope = 2.0 / f32::from(ratio_x2) - 1.0;
            assert_eq!(octave_ratio(slope), libm::exp2f(slope));
        }
        for amount in 0..=128_u8 {
            let octaves = f32::from(amount) * (5.0 / 128.0);
            let expected = libm::exp2f(octaves).to_bits();
            assert!(octave_ratio(octaves).to_bits().abs_diff(expected) <= 1);
        }
    }

    #[test]
    fn fm1_chorus_and_initial_filter_match_libm() {
        // The chorus uses the hardware period. The pattern filter uses
        // the rounded frame rate for both ends of its sweep.
        let period = 544.0 / 24_000_000.0;
        for hz in [9950.0, 9000.0] {
            let x = PI * (hz * period);
            assert_eq!(prewarp(x), libm::tanf(x));
        }
        let initial = crate::PatternFilterControls::INITIAL;
        let octaves = f32::from(initial.amount) * (5.0 / 128.0);
        assert_eq!(octave_ratio(octaves), libm::exp2f(octaves));

        // The FM-1 panel snaps the initial 320 Hz to detent 30 (313 Hz).
        for cutoff in [f32::from(initial.cutoff_hz), 313.0] {
            for hz in [cutoff, cutoff * octave_ratio(octaves)] {
                let x = PI * (hz / 44_118.0);
                assert_eq!(prewarp(x), libm::tanf(x));
            }
        }
    }

    #[test]
    fn cutoff_sweep_is_increasing_and_within_two_ulps_of_tanf() {
        // For nonnegative floats the distance between bit patterns counts
        // representable steps. Sweep across the fold and include both ends.
        let mut previous = -1.0;
        for step in 0..=u16::MAX {
            let x = PI * (0.45 * (f32::from(step) / f32::from(u16::MAX)));
            let k = prewarp(x);
            assert!(k > previous, "cutoff {x}");
            assert!(
                k.to_bits().abs_diff(libm::tanf(x).to_bits()) <= 2,
                "cutoff {x}"
            );
            previous = k;
        }
    }
}
