//! How gain and mixing change the samples on a bus.
//!
//! Each standalone [`Dsp`] kernel works on equally long mono slices.
//! Each output frame depends only on the input
//! samples at that frame. The same two equations therefore work at any block
//! size, even if the host changes it between calls.
//!
//! # From a gain byte to a signal level
//!
//! The wire format stores a linear gain in steps of 1/128. For input
//! amplitude `x` and gain byte `level`, the ideal output is
//! `x * level / 128`. Thus 64 halves the amplitude, 128 passes it through,
//! and 255 gives just under double. In decibels, half amplitude is
//! `20 * log10(64 / 128)`, about -6.02 dB. A mixer adds two amplitudes.
//! Standalone kernels clip finite results to the output limits below.
//! In a [patch](crate::bytecode::Patch), arithmetic readers keep the
//! full float amplitude or a 32-bit Q23 count until the output boundary.
//!
//! A signed 24-bit word has 23 bits below the sign bit. Dividing by
//! `2^23` puts negative full scale at -1 and positive full scale one
//! count below +1. This is the Q23 convention used here.
//!
//! | Format | Representation of amplitude `x` | Output limits |
//! | --- | --- | --- |
//! | `f32` | Normalized amplitude | -1 to +1 |
//! | [`I24`] | Signed word `w` with `x = w / 2^23` | -8,388,608 to +8,388,607 counts |
//!
//! # Why a negative half-count survives
//!
//! Express the gain result in PCM counts by multiplying by `2^23`.
//! The input and output scales cancel, leaving `w * level / 128`.
//! [`Dsp::gain`] rounds fixed-point results down before clipping. The last
//! bit matters even at half gain. A positive half-count rounds to zero,
//! while a negative half-count rounds to -1.
//!
//! ```rust
//! use wavegraph_dsp::dsp::{Dsp, Software};
//! use wavegraph_core::sample::I24;
//!
//! let input = [-3, -1, 1, 3].map(I24::from_pcm_i32);
//! let mut output = [I24::SILENCE; 4];
//! Software.gain(&input, 64, &mut output);
//! assert_eq!(output.map(I24::inner), [-2, -1, 0, 1]);
//! ```
//!
//! # Why chaining output kernels sounds different
//!
//! In bytecode, mixing two copies at 0.75 gives 1.5. A tap on that sum
//! returns 1.0 while a following half gain still recovers 0.75. Calling
//! the output kernels directly clips 1.5 to 1.0 before halving, so the
//! next kernel sees a smaller signal.
//!
//! ```rust
//! use wavegraph_dsp::dsp::{Dsp, Software};
//!
//! let x = [0.75_f32, -0.75];
//! let mut intermediate = [0.0; 2];
//! let mut out = [0.0; 2];
//!
//! Software.mix(&x, &x, &mut intermediate);
//! Software.gain(&intermediate, 64, &mut out);
//! assert_eq!(out, [0.5, -0.5]);
//!
//! Software.gain(&x, 64, &mut intermediate);
//! Software.mix(&intermediate, &intermediate, &mut out);
//! assert_eq!(out, x);
//! ```
//!
//! The second routing averages normalized `f32` inputs without clipping.
//! With `I24`, each gain rounds separately. Two inputs of one count each
//! become two zeros, even though their exact average is one count.

use wavegraph_core::{BusFormat, sample::I24};

pub use wavegraph_core::Dsp;

/// Portable implementations for normalized `f32` and signed Q23 PCM.
///
/// Use this stateless backend as a reference when implementing [`Dsp`]
/// for a board. The interpreter supplies a distinct output slice and
/// allows both mix inputs to read the same bus.
#[derive(Clone, Copy, Debug, Default)]
pub struct Software;

impl Dsp<f32> for Software {
    fn bus_format() -> BusFormat<f32> {
        BusFormat::F32
    }

    fn gain(&mut self, input: &[f32], level: u8, output: &mut [f32]) {
        // One level applies to the whole block. Every byte and its
        // power-of-two scaling are exactly representable in binary32.
        let scale = f32::from(level) / 128.0;

        for (out, &sample) in output.iter_mut().zip(input) {
            *out = (sample * scale).clamp(-1.0, 1.0);
        }
    }

    fn mix(&mut self, left: &[f32], right: &[f32], output: &mut [f32]) {
        // Sum before clipping so opposite polarities can cancel. A
        // processor may have written a signal outside the nominal range.
        for ((out, &a), &b) in output.iter_mut().zip(left).zip(right) {
            *out = (a + b).clamp(-1.0, 1.0);
        }
    }
}

impl Dsp<I24> for Software {
    fn bus_format() -> BusFormat<I24> {
        BusFormat::I24
    }

    fn gain(&mut self, input: &[I24], level: u8, output: &mut [I24]) {
        // The gain is constant across the block. At or below unity the
        // result always fits, so only amplification needs a sample clip.
        if level <= 128 {
            for (out, &sample) in output.iter_mut().zip(input) {
                *out = sample.attenuate(i32::from(level));
            }
            return;
        }

        // For valid PCM, |word * level| <= 2^23 * 255 < 2^31. Keep
        // the full product so the seven fractional bits survive until
        // the division. Clipping to 24 bits here would lose headroom
        // even at unity gain.
        for (out, &sample) in output.iter_mut().zip(input) {
            // A signed shift by 7 computes floor(product / 128). Integer
            // division would truncate negative fractions toward zero.
            // Only now do we clip the result to the 24-bit output range.
            *out = I24::from_pcm_i32(sample.inner().saturating_mul(i32::from(level)) >> 7);
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Adding two I24 counts needs at most 25 signed bits."
    )]
    fn mix(&mut self, left: &[I24], right: &[I24], output: &mut [I24]) {
        // Both words already count the same units. Their sum needs one
        // extra bit, so the i32 accumulator holds it without rescaling.
        // from_pcm_i32 clips to the asymmetric rails of signed PCM.
        for ((out, &a), &b) in output.iter_mut().zip(left).zip(right) {
            *out = I24::from_pcm_i32(a.inner() + b.inner());
        }
    }
}
