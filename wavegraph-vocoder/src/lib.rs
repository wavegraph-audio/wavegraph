#![doc = include_str!("../README.md")]
#![no_std]
#![forbid(unsafe_code)]
#![allow(
    clippy::duplicate_mod,
    reason = "Each profile compiles the same DSP with different fixed-size arrays and FFT tables."
)]
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Two fixed window sizes, checked Q16 rates, and bounded local indices."
)]

mod fir;
pub mod long;
mod standard;

pub use standard::*;
pub use wavegraph_fft::{PackedRealFft, TransformError, num_complex::Complex32};

/// One stereo frame in left, right order.
pub type Stereo = [i16; 2];

/// Transport and resampling advances in Q16 frames per output frame.
///
/// At equal input and output sample rates, let T be the requested tempo
/// ratio and P = 2^(semitones/12). The phase vocoder consumes T frames
/// while producing P frames. Reading those P frames in one output frame
/// changes pitch by P and leaves the tempo at T.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rates {
    source: i32,
    step: i32,
}

impl Rates {
    /// Set a tempo multiplier in 0.88..=1.12 and a transposition in
    /// -2..=2 semitones, with equal input and output sample rates.
    /// Returns `None` for nonfinite or out-of-range requests.
    #[must_use]
    pub fn new(tempo: f32, semitones: i8) -> Option<Self> {
        if !(0.88..=1.12).contains(&tempo) {
            return None;
        }
        Self::from_q16(65_536, rounded(tempo * 65_536.), semitones)
    }

    /// Use an existing transport clock. Both advances count source frames
    /// per output frame in units of 1/65536. `unity` is the nominal sample
    /// rate ratio and `source` includes tempo changes and sync corrections.
    ///
    /// Accepts unity steps from 65,510 through 71,332 (including 44.1 and
    /// 48 kHz sources on a 44.1 kHz output), tempo within 12% of unity
    /// plus up to 128 ticks of fine sync, and -2..=2 semitones. Returns
    /// `None` outside those bounds.
    #[must_use]
    pub fn from_q16(unity: i32, source: i32, semitones: i8) -> Option<Self> {
        if !(65_510..=71_332).contains(&unity) {
            return None;
        }
        let difference = (unity * 12 + 50) / 100 + 128;
        if !(unity - difference..=unity + difference).contains(&source) {
            return None;
        }
        // Precompute 2^(s/12) so changing the pitch never calls powf on
        // the audio thread. Round only after multiplying by the base step.
        let pitch = match semitones {
            -2 => 0.890_898_7_f32,
            -1 => 0.943_874_3,
            0 => 1.0,
            1 => 1.059_463_1,
            2 => 1.122_462,
            _ => return None,
        };
        #[allow(
            clippy::cast_precision_loss,
            reason = "Validated unity fits exactly in binary32."
        )]
        let step = rounded(pitch * unity as f32);
        Some(Self { source, step })
    }

    /// Advance the source cursor by this many Q16 ticks for each
    /// output frame, including during the initial warmup.
    #[must_use]
    pub const fn source_step(self) -> u32 {
        self.source.cast_unsigned()
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Q16 steps are below 81000 and local offsets below 4096."
)]
fn rounded(x: f32) -> i32 {
    (x + 0.5_f32.copysign(x)) as i32
}

/// Scalar operations used by the peak tracker and stereo phase rotation.
///
/// Both window sizes accept any [`PackedRealFft`] independently of these
/// operations. Override individual methods to use a DSP. Each default
/// uses libm, with angles in radians for the argument and half turns for
/// the rotation so a device can evaluate sin(pi*x) directly.
pub trait PhaseMath {
    /// Argument of a complex number in radians.
    #[must_use]
    fn atan2(y: f32, x: f32) -> f32 {
        libm::atan2f(y, x)
    }

    /// Sine and cosine of a phase measured in half turns.
    #[must_use]
    fn sin_cos_pi(phase: f32) -> (f32, f32) {
        libm::sincosf(core::f32::consts::PI * phase)
    }

    /// Square root of a nonnegative spectral power.
    #[must_use]
    fn sqrt(power: f32) -> f32 {
        libm::sqrtf(power)
    }
}

/// Portable phase arithmetic used by [`PhaseVocoder::process`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Libm;

impl PhaseMath for Libm {}

/// Completion points for callers measuring the cost of a hop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    /// Onset alignment and both forward transforms.
    Analysis,
    /// Peak selection and phase rotation.
    Rotation,
    /// Both inverse transforms.
    Inverse,
    /// Overlap-add and PCM conversion, before resampling.
    Synthesis,
}

#[cfg(test)]
#[test]
fn rates_reject_invalid_clocks_before_processing() {
    for tempo in [f32::NAN, f32::INFINITY, -1., 0., 0.879, 1.121] {
        assert!(Rates::new(tempo, 0).is_none());
    }
    for (unity, source, shift) in [
        (65_536, 65_536, -3),
        (65_536, 65_536, 3),
        (65_510, 0, 0),
        (65_536, i32::MAX, 0),
        (i32::MIN, 1, 0),
        (i32::MAX, 1, 0),
    ] {
        assert!(Rates::from_q16(unity, source, shift).is_none());
    }
    assert_eq!(Rates::new(1., 2).expect("unity").source_step(), 65_536);
}
