//! Type IV via a borrowed half-length FFT. Pairing a real sample with
//! its reflection lets one complex product compute two real bins.

#![forbid(unsafe_code)]

use core::fmt;
use num_complex::Complex;

use super::{
    Dct4, DctNum, Dst4, RequiredScratch, TransformType4, array_utils::into_complex_mut,
    checked_scratch, twiddles::single_twiddle,
};
use crate::{Fft, FftDirection, Length, TransformError, algorithm::butterflies::Butterfly9};

/// A length-`N` DCT-IV or DST-IV built from a borrowed forward FFT of
/// length `M = N/2`. Supply `M` complex rotations once, then reserve `N`
/// real scratch values plus twice the FFT's complex scratch length.
///
/// A 9-point FFT, for instance, handles 18 coefficients from a long MP3
/// block. Use the same plan for both directions and normalize once.
///
/// ```
/// use wavegraph_fft::{
///     FftDirection, algorithm::butterflies::Butterfly9,
///     dct::{Dct4, Dct4ViaFft}, num_complex::Complex32,
/// };
///
/// let fft = Butterfly9::new(FftDirection::Forward);
/// let mut rotations = [Complex32::default(); 9];
/// let plan = Dct4ViaFft::new(&fft, &mut rotations)?;
/// let mut samples = [0.0; 18];
/// samples[3] = 1.0;
/// let mut work = [0.0; 18];
/// plan.process_dct4_with_scratch(&mut samples, &mut work)?;
/// plan.process_dct4_with_scratch(&mut samples, &mut work)?;
/// assert!((samples[3] / 9.0 - 1.0).abs() < 1e-5);
/// # Ok::<(), wavegraph_fft::TransformError>(())
/// ```
pub struct Dct4ViaFft<'a, T, F: ?Sized> {
    fft: &'a F,
    rotations: &'a [Complex<T>],
    scratch_len: usize,
}

impl Dct4ViaFft<'static, f32, Butterfly9<f32>> {
    /// A precomputed 18-point type-IV plan for long MPEG Layer III blocks.
    /// The FFT and rotations can stay in read-only memory. The in-place
    /// method takes 18 real scratch samples. [`Self::process_dct4_immutable`]
    /// keeps the same workspace on the stack.
    pub const F32_18: Self = Self {
        fft: &Butterfly9::FORWARD,
        // As in new(), M = 9 gives exp(-2 pi i (8j+1) / 288) on both
        // sides of the FFT. Round each component from binary64 to binary32.
        rotations: &[
            Complex::new(0.999_762, -0.021_814_885),
            Complex::new(0.980_785_25, -0.195_090_32),
            Complex::new(0.932_007_85, -0.362_438_05),
            Complex::new(0.854_911_86, -0.518_773_26),
            Complex::new(0.751_839_8, -0.659_345_8),
            Complex::new(0.625_923_45, -0.779_884_46),
            Complex::new(0.480_988_77, -0.876_726_75),
            Complex::new(0.321_439_47, -0.946_930_1),
            Complex::new(0.152_123_39, -0.988_361_54),
        ],
        // Nine complex pairs fill the buffer. Butterfly9 needs no extra work.
        scratch_len: 18,
    };
}

impl<T, F: ?Sized> fmt::Debug for Dct4ViaFft<'_, T, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dct4ViaFft")
            .field("len", &self.len())
            .field("scratch_len", &self.scratch_len)
            .finish_non_exhaustive()
    }
}

impl<T: DctNum> Dct4ViaFft<'_, T, Butterfly9<T>> {
    /// Compute an 18-point DCT-IV directly from a separate input block.
    /// The nine complex temporaries are initialized by the input rotations.
    /// This saves copying the input and clearing scratch on each subband.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The nine indices give positions 0 through 17. The remaining operations are floating-point rotations."
    )]
    pub fn process_dct4_immutable(&self, input: &[T; 18], output: &mut [T; 18]) {
        // In the factorization below, sample 2j supplies the cosine term
        // and its reflection 17-2j supplies the sine term. The first
        // rotation accounts for the half-sample offset before the FFT.
        let pack = |j: usize| Complex::new(input[j * 2], input[17 - j * 2]) * self.rotations[j];

        // Rotate bin k a second time. Its real part gives bin 2k and
        // its negative imaginary part gives the reflected odd bin.
        let mut unpack = |k: usize, z: Complex<T>| {
            let bin = z * self.rotations[k];
            output[k * 2] = bin.re;
            output[17 - k * 2] = -bin.im;
        };

        // Keep the indices constant even under size optimization. Both
        // passes visit the same nine pairs and the FFT needs no scratch.
        macro_rules! pairs {
            ($($i:literal),+) => {{
                let mut packed = [$(pack($i)),+];
                self.fft.process_with_scratch(&mut packed, &mut []).expect("exactly one nine-point block with zero scratch");
                $(unpack($i, packed[$i]);)+
            }};
        }
        pairs!(0, 1, 2, 3, 4, 5, 6, 7, 8);
    }
}

impl<'a, T: DctNum, F: Fft<T> + ?Sized> Dct4ViaFft<'a, T, F> {
    /// Fills the first `fft.len()` rotations. Trigonometry runs only here.
    ///
    /// # Errors
    ///
    /// Returns an error on an inverse or empty FFT, insufficient rotation space,
    /// or a transform whose rotation period or scratch size overflows.
    pub fn new(fft: &'a F, rotations: &'a mut [Complex<T>]) -> Result<Self, TransformError> {
        if fft.fft_direction() != FftDirection::Forward {
            return Err(TransformError::InvalidDirection);
        }
        let m = fft.len();
        let scratch_len = super::fft_storage::<T>(m, fft.get_inplace_scratch_len())?;
        let rotations = rotations
            .get_mut(..m)
            .ok_or(TransformError::LengthMismatch)?;

        fill_rotations(rotations)?;
        Ok(Self {
            fft,
            rotations,
            scratch_len,
        })
    }

    fn transform(&self, buffer: &mut [T], scratch: &mut [T]) -> Result<(), TransformError> {
        let (packed, work) = into_complex_mut(scratch).split_at_mut(self.rotations.len());
        pack(self.rotations, buffer, packed);
        self.fft.process_with_scratch(packed, work)?;
        unpack(self.rotations, packed, buffer);
        Ok(())
    }
}

pub(crate) fn fill_rotations<T: DctNum>(
    rotations: &mut [Complex<T>],
) -> Result<(), TransformError> {
    // For even sample 2j and even bin 2k, expand the DCT-IV angle
    // pi (2j + 1/2)(2k + 1/2) / N
    // = 2 pi jk / M + pi (j + k + 1/4) / N.
    // The FFT supplies the first term. Split 1/4 equally between
    // the j and k rotations. In turns, (j + 1/8)/(2N) = (8j+1)/(32M).
    let period = super::period(rotations.len(), 32)?;
    for (j, w) in rotations.iter_mut().enumerate() {
        *w = single_twiddle((j << 3) | 1, period);
    }
    Ok(())
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "phase rotations multiply complex floating-point values"
)]
pub(crate) fn pack<T: DctNum>(rotations: &[Complex<T>], buffer: &[T], packed: &mut [Complex<T>]) {
    // Reflection across the block maps 2j to N-1-2j. At even bin
    // 2k its cosine becomes sin(theta), where theta is the angle
    // above. Thus Re((a + i b) exp(-i theta)) adds both contributions.
    for ((z, &w), (&a, &b)) in packed
        .iter_mut()
        .zip(rotations)
        .zip(buffer.iter().step_by(2).zip(buffer.iter().rev().step_by(2)))
    {
        *z = Complex::new(a, b) * w;
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "k < N/2 bounds both bin indices. The remaining operations are complex products and a sign change."
)]
pub(crate) fn unpack<T: DctNum>(rotations: &[Complex<T>], packed: &[Complex<T>], buffer: &mut [T]) {
    // At the reflected bin N-1-2k the weights become sin(theta)
    // and -cos(theta). The negative imaginary part gives that bin.
    for (k, (&z, &w)) in packed.iter().zip(rotations).enumerate() {
        let bin = z * w;
        buffer[k * 2] = bin.re;
        buffer[buffer.len() - 1 - k * 2] = -bin.im;
    }
}

impl<T, F: ?Sized> Length for Dct4ViaFft<'_, T, F> {
    fn len(&self) -> usize {
        self.rotations.len() << 1
    }
}

impl<T, F: ?Sized> RequiredScratch for Dct4ViaFft<'_, T, F> {
    fn get_scratch_len(&self) -> usize {
        self.scratch_len
    }
}

impl<T: DctNum, F: Fft<T> + ?Sized> Dct4<T> for Dct4ViaFft<'_, T, F> {
    fn process_dct4_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let work = checked_scratch(self.len(), self.scratch_len, buffer, scratch)?;
        self.transform(buffer, work)
    }
}

impl<T: DctNum, F: Fft<T> + ?Sized> Dst4<T> for Dct4ViaFft<'_, T, F> {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "negation of odd floating-point bins"
    )]
    fn process_dst4_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let work = checked_scratch(self.len(), self.scratch_len, buffer, scratch)?;
        // cos((k + 1/2) pi - theta) = (-1)^k sin(theta).
        // Reverse the samples to reflect the angle, then remove that sign.
        buffer.reverse();
        self.transform(buffer, work)?;
        for x in buffer.iter_mut().skip(1).step_by(2) {
            *x = -*x;
        }
        Ok(())
    }
}

impl<T: DctNum, F: Fft<T> + ?Sized> TransformType4<T> for Dct4ViaFft<'_, T, F> {}

// DST-IV would reverse its argument before processing the DCT. Even
// that permutation must wait for validation of *both* caller slices.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(7)]
fn dst4_rejection_before_reversal() {
    use crate::algorithm::butterflies::Butterfly2;

    // Coefficients are immaterial. No multiply should run on rejection.
    let fft = Butterfly2::new(FftDirection::Forward);
    let plan = Dct4ViaFft {
        fft: &fft,
        rotations: &[Complex::new(1.0, 0.0); 2],
        scratch_len: 4,
    };

    let n = usize::from(kani::any::<u8>());
    let work = usize::from(kani::any::<u8>());
    kani::assume(n <= 5 && work <= 5);
    kani::assume(n != 4 || work < 4);

    let mut input: [f32; 5] = kani::any();
    let mut scratch: [f32; 5] = kani::any();
    let watch = usize::from(kani::any::<u8>());
    kani::assume(watch < 5);
    let before = (input[watch].to_bits(), scratch[watch].to_bits());

    let result = plan.process_dst4_with_scratch(&mut input[..n], &mut scratch[..work]);
    let error = if n == 4 {
        TransformError::InsufficientScratch
    } else {
        TransformError::LengthMismatch
    };
    assert!(result == Err(error));
    assert!(before == (input[watch].to_bits(), scratch[watch].to_bits()));
    kani::cover!(n == 4 && work == 3 && watch == 0, "short by one sample");
    kani::cover!(n == 5 && work == 5, "extra input sample");
}
