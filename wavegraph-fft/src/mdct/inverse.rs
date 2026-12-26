//! Unwindowed synthesis with immutable bins and caller-owned storage.
//!
//! This is the transpose of the fold in `mdct`, with the same phase
//! convention as the Princen, Johnson, and Bradley sum given there.
//! The application chooses its own transition windows and overlap.

use crate::{FftDirection, algorithm::Radix2};
use num_complex::Complex32;
use num_traits::Float;

/// Prepare `N/2` rotations for an unwindowed inverse with `N` bins.
/// The requested gain `scale` applies once to the entire cosine sum.
///
/// For paired indices 2j and 2k the DCT-IV phase separates into
/// `2 pi jk / (N/2) + pi (j + k + 1/4) / N`. The FFT supplies the
/// first term. Each rotation supplies 1/8 of a sample and a factor
/// of `sqrt(abs(scale))`. An extra quarter turn on each
/// rotation negates the result when the gain is negative.
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Generate each coefficient in f64 and round once for f32 storage."
)]
pub fn fill_imdct_rotations(rotations: &mut [Complex32], scale: f64) {
    let half = rotations.len() as f64;
    let step = core::f64::consts::FRAC_PI_2 / half;
    let offset = if scale.is_sign_negative() {
        half + 0.125
    } else {
        0.125
    };
    let radius = Float::sqrt(scale.abs());
    for (j, rotation) in rotations.iter_mut().enumerate() {
        let angle = step * (j as f64 + offset);
        let re = radius * Float::cos(angle);
        let im = radius * Float::sin(angle);
        *rotation = Complex32::new(re as f32, im as f32);
    }
}

/// Prepare the first half of the roots for a forward FFT. A table
/// of `N/4` entries serves an `N`-bin inverse and all shorter powers
/// of two. For example, AAC reuses the long table for short blocks.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Use f64 angles for the root grid and round once to f32."
)]
pub fn fill_fft_roots(roots: &mut [Complex32]) {
    let step = core::f64::consts::PI / roots.len() as f64;
    for (k, root) in roots.iter_mut().enumerate() {
        let angle = step * k as f64;
        *root = Complex32::new(Float::cos(angle) as f32, -Float::sin(angle) as f32);
    }
}

/// Overwrite `2N` samples from `N` immutable spectral coefficients.
/// The codec can then select its own left and right windows.
///
/// Use [`fill_imdct_rotations`] and [`fill_fft_roots`] once at setup.
/// Both tables can also live in read-only storage.
///
/// # Panics
///
/// Panics unless `N >= 4` is a power of two, `output` has length
/// `2N`, `scratch` and `rotations` have length `N/2`, and `roots`
/// has a power-of-two length of at least `N/4`.
pub fn imdct_with_scratch(
    bins: &[f32],
    output: &mut [f32],
    scratch: &mut [Complex32],
    rotations: &[Complex32],
    roots: &[Complex32],
) {
    let fft = Radix2::from_roots(bins.len() / 2, FftDirection::Forward, roots)
        .expect("power-of-two inverse and matching root grid");
    try_imdct_with_fft(bins, output, scratch, rotations, |work| {
        fft.process(work);
        Ok::<(), core::convert::Infallible>(())
    })
    .unwrap_or_else(|never| match never {});
}

/// Synthesize without windowing using a caller-supplied, unnormalized
/// forward FFT on `N/2` complex values. Pass a closure that borrows
/// the engine for this call, for example `|z| plan.process(engine, z)`.
/// Prepare the gain and phase with [`fill_imdct_rotations`].
///
/// # Errors
///
/// Propagates the FFT error. Only scratch may have changed, so the
/// decoder can retry the same bins in software before advancing overlap.
///
/// # Panics
///
/// Panics unless the input length `N` is a positive multiple of four,
/// `output` has length `2N`, and both complex slices have length `N/2`.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Each pair writes two adjacent samples inside each checked quarter."
)]
pub fn try_imdct_with_fft<E>(
    bins: &[f32],
    output: &mut [f32],
    scratch: &mut [Complex32],
    rotations: &[Complex32],
    forward: impl FnOnce(&mut [Complex32]) -> Result<(), E>,
) -> Result<(), E> {
    let n = bins.len();
    let half = n / 2;
    assert!(n > 0 && n.is_multiple_of(4));
    assert_eq!(output.len(), 2 * n);
    assert_eq!(scratch.len(), half);
    assert_eq!(rotations.len(), half);

    // Pair the even coefficient with its reflected odd partner.
    // The negative sign folds in the sign of the last two quarters.
    // Conjugation selects the negative phase of the forward FFT.
    for (j, (slot, phase)) in scratch.iter_mut().zip(rotations).enumerate() {
        let even = bins[2 * j];
        let odd = bins[n - 1 - 2 * j];
        *slot = Complex32::new(-even, -odd) * phase.conj();
    }
    forward(scratch)?;

    // For the DCT-IV result D, the second rotation gives the pair
    // (-D[2k], -D[N-1-2k]). Reflect the high half H and low half L
    // to form [H, -reverse(H), -reverse(L), -L]. Taking FFT bins
    // from opposite ends produces adjacent pairs in all four quarters.
    let (left, right) = output.split_at_mut(n);
    let (a, b) = left.split_at_mut(half);
    let (c, d) = right.split_at_mut(half);
    for i in 0..half / 2 {
        let j = half - 1 - i;
        let low = rotations[i] * scratch[i].conj();
        let high = rotations[j] * scratch[j].conj();
        let f = 2 * i;
        let r = half - 2 - f;
        a[r] = -high.re;
        a[r + 1] = -low.im;
        b[f] = low.im;
        b[f + 1] = high.re;
        c[r] = high.im;
        c[r + 1] = low.re;
        d[f] = low.re;
        d[f + 1] = high.im;
    }
    Ok(())
}
