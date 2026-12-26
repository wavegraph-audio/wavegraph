//! Real transforms using one complex FFT of half the input length.
//!
//! Pair processing adapts [resonant-fft 0.4.0](https://github.com/TheKoren/resonant/blob/c7bfb35316f2ad0b2aaf8c7fd2378beb877f27f1/resonant-fft/src/rfft.rs#L71-L119).
//! Both directions reuse the plan's roots. WaveGraph keeps an
//! unnormalized inverse, including at DC and Nyquist.

#![forbid(unsafe_code)]

use core::fmt;
use num_complex::Complex;
use num_traits::Float;

use crate::{
    Fft, FftDirection, FftNum, Length, TwiddleTable,
    algorithm::{Radix2, Radix2Error},
    array_utils::into_complex_mut,
    twiddles::rotate_90,
};
#[cfg(feature = "alloc")]
use crate::{FftPlanner, twiddles::compute_twiddle};
#[cfg(feature = "alloc")]
use alloc::{boxed::Box, sync::Arc};

/// An invalid block length or insufficient storage for a real transform.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RealFftError {
    /// Pairing samples requires a positive even length.
    InvalidLength,
    /// The borrowed radix-2 path requires a power of two.
    NotPowerOfTwo,
    /// The supplied roots do not cover the requested transform.
    TableTooShort,
}

impl fmt::Display for RealFftError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength => f.write_str("real FFT length must be positive and even"),
            Self::NotPowerOfTwo => f.write_str("borrowed real FFT length must be a power of two"),
            Self::TableTooShort => f.write_str("real FFT needs N/2 complex roots"),
        }
    }
}

impl core::error::Error for RealFftError {}

impl From<Radix2Error> for RealFftError {
    fn from(error: Radix2Error) -> Self {
        match error {
            Radix2Error::InvalidLength => Self::NotPowerOfTwo,
            Radix2Error::TableTooShort => Self::TableTooShort,
        }
    }
}

/// A bidirectional FFT for one block of `N` real samples.
///
/// The spectrum contains `N/2 + 1` complex bins, starting at DC and ending
/// at Nyquist. The negative frequencies are their complex conjugates.
/// Both directions are unnormalized. A round trip scales samples by `N`.
///
/// [`Self::new`] and [`Self::from_table`] use a power-of-two length and
/// need no scratch. With `alloc`, `FftPlanner::plan_fft_real` supports
/// any positive even length and selects the available FFT backend.
/// All three paths use caller-owned buffers during processing.
///
/// ```
/// use wavegraph_fft::{RealFft, TwiddleTable, num_complex::Complex32};
///
/// static ROOTS: TwiddleTable<f32, 1024> = TwiddleTable::<f32, 1024>::new();
/// let plan = RealFft::from_table(1024, &ROOTS)?;
/// let mut samples = [0.0; 1024];
/// samples[0] = 1.0;
/// let mut bins = [Complex32::default(); 513];
/// plan.forward(&samples, &mut bins, &mut []);
/// assert!(bins.iter().all(|z| z.re == 1.0 && z.im == 0.0));
/// plan.inverse(&bins, &mut samples, &mut []);
/// assert_eq!(samples[0], 1024.0);
/// # Ok::<(), wavegraph_fft::RealFftError>(())
/// ```
pub struct RealFft<'a, T> {
    backend: Backend<'a, T>,
}

enum Backend<'a, T> {
    // Keep the N-point grid. Its first log2(N)-1 stages give the
    // M = N/2 FFT, and its final roots separate the two real spectra.
    Borrowed(Radix2<'a, T>),
    #[cfg(feature = "alloc")]
    Planned {
        forward: Arc<dyn Fft<T>>,
        inverse: Arc<dyn Fft<T>>,
        roots: Box<[Complex<T>]>,
    },
}

impl<T: FftNum> fmt::Debug for RealFft<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RealFft")
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

impl<T: FftNum> Length for RealFft<'_, T> {
    fn len(&self) -> usize {
        match &self.backend {
            Backend::Borrowed(plan) => plan.len(),
            #[cfg(feature = "alloc")]
            Backend::Planned { forward, .. } => forward.len() << 1,
        }
    }
}

fn check_len(n: usize) -> Result<(), RealFftError> {
    if n == 0 || !n.is_multiple_of(2) {
        Err(RealFftError::InvalidLength)
    } else {
        Ok(())
    }
}

#[cfg(feature = "alloc")]
impl<T: FftNum + Float> FftPlanner<T> {
    /// Plans a real transform of `len` samples in both directions.
    ///
    /// Both half-length FFTs use this planner's caches and CPU selection.
    /// The returned plan owns its roots and can outlive the planner.
    ///
    /// # Errors
    ///
    /// Returns [`RealFftError::InvalidLength`] for an odd or zero length.
    pub fn plan_fft_real(&mut self, len: usize) -> Result<RealFft<'static, T>, RealFftError> {
        check_len(len)?;
        let m = len / 2;
        // Each rotation supplies a pair of reflected bins. Store only
        // the first quadrant, including index zero for direct indexing.
        let roots = (0..=m / 2)
            .map(|k| compute_twiddle(k, len, FftDirection::Forward))
            .collect();
        Ok(RealFft {
            backend: Backend::Planned {
                forward: self.plan_fft_forward(m),
                inverse: self.plan_fft_inverse(m),
                roots,
            },
        })
    }
}

impl<'a, T: FftNum + Float> RealFft<'a, T> {
    /// Initializes `len / 2` forward roots in caller-owned storage.
    ///
    /// # Errors
    ///
    /// Returns a [`RealFftError`] without writing the table if `len` is
    /// not a power of two of at least two, or if the table is too short.
    pub fn new(len: usize, table: &'a mut [Complex<T>]) -> Result<Self, RealFftError> {
        check_len(len)?;
        let plan = Radix2::new(len, FftDirection::Forward, table)?;
        Ok(Self {
            backend: Backend::Borrowed(plan),
        })
    }

    /// Borrows a read-only table for this length or a larger power of two.
    ///
    /// # Errors
    ///
    /// Returns a [`RealFftError`] unless `len` is a power of two from
    /// `2` through `2 * HALF`.
    pub fn from_table<const HALF: usize>(
        len: usize,
        table: &'a TwiddleTable<T, HALF>,
    ) -> Result<Self, RealFftError> {
        check_len(len)?;
        let plan = Radix2::from_table(len, FftDirection::Forward, table)?;
        Ok(Self {
            backend: Backend::Borrowed(plan),
        })
    }

    /// Number of complex values in the nonnegative half of the spectrum.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "half a usize plus one always fits"
    )]
    pub fn bins_len(&self) -> usize {
        self.len() / 2 + 1
    }

    /// Scratch size in complex values, sufficient for either direction.
    #[must_use]
    pub fn get_scratch_len(&self) -> usize {
        match &self.backend {
            Backend::Borrowed(_) => 0,
            #[cfg(feature = "alloc")]
            Backend::Planned {
                forward, inverse, ..
            } => forward
                .get_inplace_scratch_len()
                .max(inverse.get_inplace_scratch_len()),
        }
    }

    fn check(&self, bins: usize, scratch: usize) {
        assert_eq!(bins, self.bins_len(), "expected DC through Nyquist");
        assert!(
            scratch >= self.get_scratch_len(),
            "insufficient real FFT scratch"
        );
    }

    /// Transforms a real block, preserving the samples.
    ///
    /// # Panics
    ///
    /// Panics unless the sample and bin counts are exact and scratch
    /// has at least [`Self::get_scratch_len`] complex values.
    pub fn forward(&self, samples: &[T], bins: &mut [Complex<T>], scratch: &mut [Complex<T>]) {
        assert_eq!(samples.len(), self.len(), "expected one real block");
        self.check(bins.len(), scratch.len());

        // Store adjacent samples x[2j], x[2j+1] as one value z[j].
        // This fills the first M bins. The extra slot will hold Nyquist.
        for (z, &[even, odd]) in bins.iter_mut().zip(samples.as_chunks::<2>().0) {
            *z = Complex::new(even, odd);
        }
        self.analyze(bins, scratch);
    }

    /// Transforms adjacent pairs in place. Store even samples in the real
    /// parts of the first `N/2` values and odd samples in the imaginary
    /// parts. The final value is unused on input and holds Nyquist on return.
    ///
    /// # Panics
    ///
    /// Panics on a wrong bin count or insufficient scratch.
    pub fn forward_packed(&self, bins: &mut [Complex<T>], scratch: &mut [Complex<T>]) {
        self.check(bins.len(), scratch.len());
        self.analyze(bins, scratch);
    }

    /// Synthesizes a real block, preserving the spectrum. Imaginary parts
    /// at DC and Nyquist are ignored because both bins are self-conjugate.
    ///
    /// # Panics
    ///
    /// Panics unless the sample and bin counts are exact and scratch
    /// has at least [`Self::get_scratch_len`] complex values.
    pub fn inverse(&self, bins: &[Complex<T>], samples: &mut [T], scratch: &mut [Complex<T>]) {
        assert_eq!(samples.len(), self.len(), "expected one real block");
        self.check(bins.len(), scratch.len());
        // The inverse FFT writes adjacent pairs directly into the output.
        // This uses the same checked pair view as the DCT kernels.
        let m = self.len() / 2;
        let packed = into_complex_mut(samples);
        packed.copy_from_slice(&bins[..m]);
        self.synthesize(packed, bins[m].re, scratch);
    }

    /// Synthesizes in place using the layout of [`Self::forward_packed`].
    /// The last slot is cleared. The same endpoint rules as [`Self::inverse`]
    /// apply.
    ///
    /// # Panics
    ///
    /// Panics on a wrong bin count or insufficient scratch.
    pub fn inverse_packed(&self, bins: &mut [Complex<T>], scratch: &mut [Complex<T>]) {
        self.check(bins.len(), scratch.len());
        let (packed, end) = bins.split_at_mut(self.len() / 2);
        self.synthesize(packed, end[0].re, scratch);
        end[0] = Complex::new(T::zero(), T::zero());
    }

    fn inner(&self, direction: FftDirection, data: &mut [Complex<T>], scratch: &mut [Complex<T>]) {
        match &self.backend {
            Backend::Borrowed(plan) => plan.half_len(direction).process_with_scratch(data, scratch),
            #[cfg(feature = "alloc")]
            Backend::Planned {
                forward, inverse, ..
            } => {
                let fft = match direction {
                    FftDirection::Forward => forward,
                    FftDirection::Inverse => inverse,
                };
                fft.process_with_scratch(data, scratch);
            }
        }
    }

    #[allow(clippy::arithmetic_side_effects, reason = "sums of real samples")]
    fn analyze(&self, bins: &mut [Complex<T>], work: &mut [Complex<T>]) {
        let (data, end) = bins.split_at_mut(self.len() / 2);
        self.inner(FftDirection::Forward, data, work);

        // Z[0] contains the separate even and odd sums. DC adds them,
        // while Nyquist alternates signs and takes their difference.
        let z = data[0];
        data[0] = Complex::new(z.re + z.im, T::zero());
        end[0] = Complex::new(z.re - z.im, T::zero());
        self.pairs::<false>(data);
    }

    #[allow(clippy::arithmetic_side_effects, reason = "sums of real bins")]
    fn synthesize(&self, data: &mut [Complex<T>], nyquist: T, work: &mut [Complex<T>]) {
        // The sum and difference give twice the even and odd DC bins.
        // Keep this factor of two in every bin for the N-point gain.
        let dc = data[0].re;
        data[0] = Complex::new(dc + nyquist, dc - nyquist);
        self.pairs::<true>(data);
        self.inner(FftDirection::Inverse, data, work);
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "k <= M/2 bounds both reflected indices and the root index. Remaining arithmetic is floating point."
    )]
    fn pairs<const INVERSE: bool>(&self, data: &mut [Complex<T>]) {
        let m = data.len();
        let (roots, stride) = match &self.backend {
            Backend::Borrowed(plan) => plan.final_roots(),
            #[cfg(feature = "alloc")]
            Backend::Planned { roots, .. } => (roots.as_ref(), 1),
        };

        // Write E and O for the M-point FFTs of the even and odd samples.
        // Both sequences are real, so Z[k] = E + i O and conj(Z[M-k]) =
        // E - i O. Adding and subtracting separates the two contributions.
        let half = T::from_f64(0.5).expect("one half is exact");
        for k in 1..=m / 2 {
            let a = data[k];
            let b = data[m - k].conj();
            let w = roots[k * stride];

            let (sum, rotation) = if INVERSE {
                // X[k] = E + W O, conj(X[M-k]) = E - W O. Undo the
                // rotation with i conj(W). Omitting both halves gives
                // 2Z, so the unnormalized M-point inverse yields N*x.
                (a + b, rotate_90(w.conj() * (a - b), FftDirection::Inverse))
            } else {
                // A delay of one real sample multiplies O by W = exp(-2 pi i k/N).
                // Compute W O = -i W (a-b)/2 once for both output bins.
                (
                    (a + b) * half,
                    rotate_90(w * ((a - b) * half), FftDirection::Forward),
                )
            };

            // Read both inputs before overwriting either. When k = M/2
            // the pair coincides and the first result is already complete.
            data[k] = sum + rotation;
            if m - k != k {
                data[m - k] = (sum - rotation).conj();
            }
        }
    }
}
