//! One packed real transform for both decks. Before analysis the real
//! and imaginary components hold consecutive time samples. A real input
//! of length N has N/2 + 1 independent bins, including DC and Nyquist.
//! Both backends leave the inverse gain N for the synthesis window.
//! The forward pass knows its PCM16 input bound. Use it to skip the
//! general AC791N adapter's per-channel peak and absolute-sum scan.
#![forbid(unsafe_code)]

use wavegraph_fft::{PackedRealFft, num_complex::Complex32};
#[cfg(not(target_os = "none"))]
use wavegraph_fft::{RealFft, TwiddleTable};
use wavegraph_vocoder::{BINS, PhaseMath, WINDOW as N};
#[cfg(target_os = "none")]
use {
    core::num::NonZeroU32,
    fm1::fft::{Plan, Storage},
    wavegraph_fft::ac791n::Engine,
    wavegraph_fm1_core::fft::{Fm1Engine, Fm1Plan},
};

// A periodic Hann sums to N/2. Even at the PCM16 negative rail the
// absolute forward sum is at most 4 * 32768 * 512 = 2^26, plus the
// rounding of 1024 samples. This stays below the 2^27 limit used by
// wavegraph_fft::ac791n. The AC791N inverse divides by N for this size.
const _: () = assert!(N == 1024 && BINS == 513);
const FORWARD: f32 = 4.;

// For |x| <= 2^22, adding 3 * 2^22 brings either sign into [2^23,2^24].
// Binary32 spacing there is exactly one. The signed distance between
// the rounded sum's bit pattern and the bias gives nearest-even x.
#[inline(always)]
fn quantize(x: f32) -> i32 {
    debug_assert!(x.abs() <= 4_194_304.);
    const BIAS: f32 = 12_582_912.;
    (x + BIAS)
        .to_bits()
        .wrapping_sub(BIAS.to_bits())
        .cast_signed()
}

/// Accelerate phase rotations independently of the transform engine.
pub(super) struct Copex;

impl PhaseMath for Copex {
    // The input to phase arithmetic is the quantized FFT. Products of
    // quarter-integer lanes are zero or normal and fit the COPEX range.
    #[inline]
    fn atan2(y: f32, x: f32) -> f32 {
        pi32v2::copex::atan2(y, x)
    }

    #[inline]
    fn sin_cos_pi(phase: f32) -> (f32, f32) {
        pi32v2::copex::sin_cos_pi(phase)
    }

    #[inline]
    fn sqrt(power: f32) -> f32 {
        pi32v2::copex::sqrt(power)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Length,
    NonFinite,
    Engine,
}

// This private adapter accepts Hann-windowed PCM16. The proven forward
// bound above lets the deck skip a second scan of both channels.
impl PackedRealFft for Fft {
    type Error = Error;

    fn bins_len(&self) -> usize {
        BINS
    }

    fn forward_packed(&mut self, bins: &mut [Complex32]) -> Result<(), Error> {
        let bins: &mut [Complex32; BINS] = bins.try_into().map_err(|_| Error::Length)?;
        if !self.transform::<false>(bins, FORWARD, 1. / FORWARD) {
            return Err(Error::Engine);
        }
        bins[0].im = 0.;
        bins[N / 2].im = 0.;
        Ok(())
    }

    fn inverse_packed(&mut self, bins: &mut [Complex32]) -> Result<(), Error> {
        let bins: &mut [Complex32; BINS] = bins.try_into().map_err(|_| Error::Length)?;
        // Imaginary DC and Nyquist do not contribute to a real signal.
        // Clear them before both scaling and DMA. Positive binary32 bit
        // patterns sort in magnitude order, including non-finite values.
        bins[0].im = 0.;
        bins[N / 2].im = 0.;
        let peak = bins.iter().fold(1_f32.to_bits(), |peak, z| {
            peak.max(z.re.abs().to_bits()).max(z.im.abs().to_bits())
        });
        if peak >= f32::INFINITY.to_bits() {
            return Err(Error::NonFinite);
        }

        // If 2^e <= peak < 2^(e+1), choose S = 2^(21-e). Every scaled
        // lane is below 2^22. Undo the engine's 1/N together with S.
        // Each exponent has bias 127, so the encoded exponents of S
        // and N/S sum to 254 + log2(N). Flooring peak at 1 also handles
        // silence without ever constructing a subnormal multiplier.
        let exponent = 254 + 21 - (peak >> 23);
        let scale = f32::from_bits(exponent << 23);
        let restore = f32::from_bits((254 + N.ilog2() - exponent) << 23);
        if !self.transform::<true>(bins, scale, restore) {
            return Err(Error::Engine);
        }
        bins[N / 2] = Complex32::default();
        Ok(())
    }
}

/// The mixer owns the engine and serializes transforms on CPU1.
#[cfg(target_os = "none")]
pub(crate) struct Fft {
    engine: Fm1Engine<{ 2 * BINS }>,
}

#[cfg(target_os = "none")]
impl Fft {
    /// Claim the engine once during board setup before moving it to CPU1.
    pub(crate) fn new(board: &fm1::Board) -> Option<Self> {
        // DMA needs one 32-bit word per component. The BSP retains the
        // storage even on timeout. Use the benchmark's poll limit per job.
        static DMA: Storage<{ 2 * BINS }> = Storage::new();
        let engine = Fm1Engine::new(board.take_fft(&DMA).ok()?, NonZeroU32::new(10_000)?);
        Some(Self { engine })
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "Round each signed raw FFT lane once to f32."
    )]
    fn transform<const INVERSE: bool>(
        &mut self,
        bins: &mut [Complex32; BINS],
        scale: f32,
        restore: f32,
    ) -> bool {
        // Select both directions through the checked BSP constructor
        // at compile time. The extra pair is output only on analysis
        // and input only on synthesis.
        let plan = const {
            let plan = Plan::real(N, INVERSE).expect("supported real FFT");
            assert!(plan.words() == 2 * BINS);
            Fm1Plan::new(plan)
        };
        let Ok(words) = self.engine.words() else {
            return false;
        };
        let input = if INVERSE { BINS } else { N / 2 };
        for (pair, z) in words.as_chunks_mut::<2>().0[..input]
            .iter_mut()
            .zip(&bins[..input])
        {
            *pair = [quantize(z.re * scale), quantize(z.im * scale)];
        }

        // End the CPU borrow before submission. A timeout leaves DMA
        // storage with the BSP and must never publish a partial spectrum.
        if self.engine.run(plan).is_err() {
            return false;
        }
        let Ok(words) = self.engine.words() else {
            return false;
        };
        let output = if INVERSE { N / 2 } else { BINS };
        for (z, &[re, im]) in bins[..output]
            .iter_mut()
            .zip(&words.as_chunks::<2>().0[..output])
        {
            *z = Complex32::new(re as f32 * restore, im as f32 * restore);
        }
        true
    }
}

/// The host radix-2 plan runs in place using a static table of roots.
#[cfg(not(target_os = "none"))]
pub(crate) struct Fft(RealFft<'static, f32>);

#[cfg(not(target_os = "none"))]
impl Fft {
    pub(crate) fn new() -> Option<Self> {
        static ROOTS: TwiddleTable<f32, { N / 2 }> = TwiddleTable::<f32, { N / 2 }>::new();
        RealFft::from_table(N, &ROOTS).ok().map(Self)
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "All integer magnitudes are at most 2^22."
    )]
    fn transform<const INVERSE: bool>(
        &mut self,
        bins: &mut [Complex32; BINS],
        scale: f32,
        restore: f32,
    ) -> bool {
        // Exercise the same lane conversion as the board. Model integer
        // rounding at the engine boundary, but not internal stage noise.
        let input = if INVERSE { BINS } else { N / 2 };
        for z in &mut bins[..input] {
            z.re = quantize(z.re * scale) as f32;
            z.im = quantize(z.im * scale) as f32;
        }
        let result = if INVERSE {
            self.0.inverse_packed(bins, &mut [])
        } else {
            self.0.forward_packed(bins, &mut [])
        };
        if result.is_err() {
            return false;
        }
        let normalization = if INVERSE { 1. / 1024. } else { 1. };
        for z in bins {
            z.re = (z.re * normalization).round_ties_even() * restore;
            z.im = (z.im * normalization).round_ties_even() * restore;
        }
        true
    }
}

#[cfg(all(test, not(target_os = "none")))]
#[test]
fn signed_bias_rounds_ties_and_full_scale_on_both_sides() {
    for (x, expected) in [
        (0.0, 0),
        (0.5, 0),
        (f32::from_bits(0x3f00_0001), 1),
        (1.5, 2),
        (2.5, 2),
        (3.5, 4),
        (131_072., 131_072),
        (4_194_303.5, 4_194_304),
        (4_194_304., 4_194_304),
    ] {
        assert_eq!(quantize(x), expected);
        assert_eq!(quantize(-x), -expected);
    }
}

#[cfg(all(test, not(target_os = "none")))]
#[test]
fn forward_rail_keeps_headroom_and_inverse_checks_only_real_endpoints() {
    let mut fft = Fft::new().expect("host real transform");
    let mut bins = [Complex32::default(); BINS];
    // At the negative rail a periodic Hann gives the maximum absolute
    // sum. The forward engine's unscaled DC equals this signed sum.
    let mut sum = 0_i32;
    for (i, z) in bins[..N / 2].iter_mut().enumerate() {
        let lane = |j: usize| {
            let t = f32::from(u16::try_from(j).expect("window index")) / 1024.;
            f32::from(i16::MIN) * (0.5 - 0.5 * (core::f32::consts::TAU * t).cos())
        };
        z.re = lane(2 * i);
        z.im = lane(2 * i + 1);
        sum += quantize(z.re * FORWARD) + quantize(z.im * FORWARD);
    }
    assert!(sum > -(1 << 27));
    fft.forward_packed(&mut bins).expect("forward FFT");
    assert!((bins[0].re + 16_777_216.).abs() < 256.);

    // Neither imaginary endpoint enters the real inverse. A bad lane
    // in any interior bin, by contrast, must stop submission.
    bins[0].im = f32::NAN;
    bins[N / 2].im = f32::INFINITY;
    fft.inverse_packed(&mut bins).expect("inverse FFT");
    assert!((bins[N / 4].re + 33_554_432.).abs() < 32_768.);
    assert_eq!(bins[N / 2], Complex32::default());
    bins[1].im = f32::NAN;
    assert_eq!(fft.inverse_packed(&mut bins), Err(Error::NonFinite));
    bins[1].im = f32::NEG_INFINITY;
    assert_eq!(fft.inverse_packed(&mut bins), Err(Error::NonFinite));
}

#[cfg(all(test, not(target_os = "none")))]
#[test]
fn wrong_lengths_leave_the_packed_input_untouched() {
    let mut fft = Fft::new().expect("host real transform");
    let original = [Complex32::new(-11., 12.); BINS + 1];
    let mut data = original;
    assert_eq!(fft.bins_len(), BINS);
    for count in [0, BINS - 1, BINS + 1] {
        assert_eq!(fft.forward_packed(&mut data[..count]), Err(Error::Length));
        assert_eq!(data, original);
        assert_eq!(fft.inverse_packed(&mut data[..count]), Err(Error::Length));
        assert_eq!(data, original);
    }
}

#[cfg(all(test, not(target_os = "none")))]
#[test]
fn delayed_impulse_checks_phase_sign_and_round_trip_gain() {
    let mut fft = Fft::new().expect("host real transform");
    let mut bins = [Complex32::default(); BINS];

    // A delay of one sample rotates bin k by -2 pi k / N radians.
    // At N/4 this gives -i, distinguishing the two Fourier conventions
    // even if an inverse with the opposite sign would hide the error.
    // A one-count impulse gives only four integer steps on this FFT.
    // Use half-scale PCM and normalize back to a unit impulse for the
    // phase and gain checks. One raw output count is 1/65536 here.
    const AMPLITUDE: f32 = 16384.;
    bins[0].im = AMPLITUDE;
    fft.forward_packed(&mut bins).expect("forward FFT");
    assert!(bins[N / 4].re.abs() < 0.0001);
    assert!((-1.0001..-0.9999).contains(&(bins[N / 4].im / AMPLITUDE)));

    fft.inverse_packed(&mut bins).expect("inverse FFT");
    for z in &mut bins {
        *z /= AMPLITUDE;
    }
    assert!((1023.99..1024.01).contains(&bins[0].im));
    assert!(bins[0].re.abs() < 0.01);
    assert!(
        bins[1..]
            .iter()
            .all(|z| z.re.abs() < 0.01 && z.im.abs() < 0.01)
    );
}
