//! Cosine transforms using the AC791N real FFT in both directions.
//!
//! J. Makhoul, [A Fast Cosine Transform in One and Two Dimensions](https://doi.org/10.1109/TASSP.1980.1163351)
//! (1980), section II, folds the even and odd samples into one real
//! sequence. A rotation of each Fourier bin gives two cosine coefficients,
//! so only the nonnegative frequencies need storage.

#![forbid(unsafe_code)]

use num_complex::Complex32;

use super::{Engine, Error, RealFft};
use crate::{FftDirection, Length, TransformError, twiddles::compute_twiddle};

/// A DCT-II and DCT-III pair backed by one real FFT plan.
///
/// Both transforms use the scaling of [`crate::dct`]. For a block of `N`
/// samples the round-trip gain is `N / 2`. Each transform submits at most one
/// hardware job, using the caller's work buffer for both the folded
/// samples and the half spectrum.
#[derive(Clone, Copy, Debug)]
pub struct Dct23<'a, P> {
    fft: RealFft<P>,
    rotations: &'a [Complex32],
}

impl<P: Copy> Length for Dct23<'_, P> {
    fn len(&self) -> usize {
        self.fft.len()
    }
}

impl<'a, P: Copy> Dct23<'a, P> {
    /// Precomputes the rotations for both directions.
    ///
    /// # Errors
    ///
    /// Rejects fewer than `N / 2 + 1` entries without writing.
    pub fn new(fft: RealFft<P>, rotations: &'a mut [Complex32]) -> Result<Self, TransformError> {
        // The offset 1/2 in cos(pi (j + 1/2) k/N) adds pi k/(2N)
        // radians. A forward root of period 4N supplies the required
        // delay w[k] = exp(-i pi k/(2N)). Here N is at most 2048.
        let rotations = rotations
            .get_mut(..fft.bins_len())
            .ok_or(TransformError::LengthMismatch)?;
        for (k, w) in rotations.iter_mut().enumerate() {
            *w = compute_twiddle(k, fft.len() << 2, FftDirection::Forward);
        }
        Ok(Self { fft, rotations })
    }

    /// Number of complex work entries for either transform.
    #[must_use]
    pub fn get_scratch_len(&self) -> usize {
        self.rotations.len()
    }

    fn scratch<'s, E>(
        &self,
        n: usize,
        work: &'s mut [Complex32],
    ) -> Result<&'s mut [Complex32], Error<E>> {
        if n != self.len() {
            return Err(Error::Length);
        }
        work.get_mut(..self.get_scratch_len())
            .ok_or(Error::InsufficientScratch)
    }

    /// Computes `C[k] = sum_j x[j] cos(pi (j + 1/2) k/N)` in place.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Length`] for a wrong block length or
    /// [`Error::InsufficientScratch`] for a short work buffer.
    /// Real FFT errors propagate before any samples are replaced.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "1 <= k < N/2 bounds N-k, and the rotations are floating point"
    )]
    pub fn dct2<E: Engine<P>>(
        &self,
        engine: &mut E,
        samples: &mut [f32],
        work: &mut [Complex32],
    ) -> Result<(), Error<E::Error>> {
        let n = self.len();
        let work = self.scratch(samples.len(), work)?;
        let m = n / 2;

        // Set y[j] = x[2j] and y[N-1-j] = x[2j+1]. After the delay
        // w[k] the FFT phases at those two positions are respectively
        // -pi (2j+1/2) k/N and +pi (2j+3/2) k/N modulo 2 pi. Their
        // cosines give the even and odd terms of C[k].
        let (groups, middle) = samples.as_chunks::<4>();
        let (front, back) = work[..m].split_at_mut(m / 2);
        for ((lo, hi), &[a, b, c, d]) in front.iter_mut().zip(back.iter_mut().rev()).zip(groups) {
            *lo = Complex32::new(a, c);
            *hi = Complex32::new(d, b);
        }

        // Each packed slot holds two consecutive y values. An odd M
        // leaves the last even and odd samples together in the middle.
        if let &[even, odd] = middle {
            back[0] = Complex32::new(even, odd);
        }
        self.fft.forward_packed(engine, work)?;

        // Write Y for the FFT of y and Z[k] = w[k] Y[k]. Since y is
        // real and w[N-k] = -i conj(w[k]), Z[N-k] = -i conj(Z[k]).
        // Its real part is -Im(Z[k]), giving both bins in one rotation.
        // DC needs no rotation and the bin M = N/2 reflects onto itself.
        samples[0] = work[0].re;
        for k in 1..m {
            let z = self.rotations[k] * work[k];
            samples[k] = z.re;
            samples[n - k] = -z.im;
        }
        samples[m] = self.rotations[m].re * work[m].re;
        Ok(())
    }

    /// Computes the transposed cosine sum with half weight on bin zero.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Length`] for a wrong block length or
    /// [`Error::InsufficientScratch`] for a short work buffer.
    /// Real FFT errors propagate before any samples are replaced.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "1 <= k < N/2 bounds N-k, and the rotations are floating point"
    )]
    pub fn dct3<E: Engine<P>>(
        &self,
        engine: &mut E,
        samples: &mut [f32],
        work: &mut [Complex32],
    ) -> Result<(), Error<E::Error>> {
        let n = self.len();
        let work = self.scratch(samples.len(), work)?;
        let m = n / 2;

        // Recover Y[k] = conj(w[k]) (C[k] - i C[N-k]). The inverse
        // real FFT has gain N and DCT-III needs N/2, so submit Y/2.
        // At M, C[M] = Y[M] cos(pi/4). Since cos(pi/4)^2 = 1/2,
        // multiplying by the same cosine yields Y[M]/2.
        work[0] = Complex32::from(0.5 * samples[0]);
        for k in 1..m {
            let pair = Complex32::new(0.5 * samples[k], -0.5 * samples[n - k]);
            work[k] = self.rotations[k].conj() * pair;
        }
        work[m] = Complex32::from(self.rotations[m].re * samples[m]);
        self.fft.inverse_packed(engine, work)?;

        // Unfold y into time order. Each slot from the front gives two
        // even samples and the matching slot from the back gives their
        // odd neighbors in reverse order.
        let (groups, middle) = samples.as_chunks_mut::<4>();
        let (front, back) = work[..m].split_at(m / 2);
        for ((lo, hi), out) in front.iter().zip(back.iter().rev()).zip(groups) {
            *out = [lo.re, hi.im, lo.im, hi.re];
        }
        if let [even, odd] = middle {
            *even = back[0].re;
            *odd = back[0].im;
        }
        Ok(())
    }
}
