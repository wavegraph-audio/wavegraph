//! Unwindowed synthesis with immutable bins and caller-owned storage.
//!
//! This is the transpose of the fold in `mdct`, with the same phase
//! convention as the Princen, Johnson, and Bradley sum given there.
//! The application chooses its own transition windows and overlap.

use crate::{
    FftDirection, TransformError,
    algorithm::{Radix2, Radix2Error},
};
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
/// # Errors
///
/// Returns an error unless `N >= 4` is a power of two, `output` has length
/// `2N`, `scratch` and `rotations` have length `N/2`, and `roots`
/// has a power-of-two length of at least `N/4`.
pub fn imdct_with_scratch(
    bins: &[f32],
    output: &mut [f32],
    scratch: &mut [Complex32],
    rotations: &[Complex32],
    roots: &[Complex32],
) -> Result<(), TransformError> {
    let fft =
        Radix2::from_roots(bins.len() / 2, FftDirection::Forward, roots).map_err(|error| {
            match error {
                Radix2Error::InvalidLength => TransformError::InvalidLength,
                Radix2Error::TableTooShort => TransformError::LengthMismatch,
            }
        })?;
    synthesize(bins, output, scratch, rotations, |work| fft.process(work))
}

/// Synthesize without windowing using a caller-supplied, unnormalized
/// forward FFT on `N/2` complex values. Pass a closure that borrows
/// the engine for this call, for example `|z| plan.process(engine, z)`.
/// Prepare the gain and phase with [`fill_imdct_rotations`].
///
/// # Errors
///
/// Rejects malformed dimensions before calling the FFT or writing either
/// buffer. The input length `N` must be a positive multiple of four, the
/// output `2N`, and both complex slices exactly `N/2`. On a
/// [`TransformError::Backend`] only scratch may have changed, so the decoder
/// can retry the same bins in software before advancing overlap.
pub fn try_imdct_with_fft<E>(
    bins: &[f32],
    output: &mut [f32],
    scratch: &mut [Complex32],
    rotations: &[Complex32],
    forward: impl FnOnce(&mut [Complex32]) -> Result<(), E>,
) -> Result<(), TransformError<E>> {
    synthesize(bins, output, scratch, rotations, |work| {
        forward(work).map_err(TransformError::Backend)
    })
}

fn validate<E>(
    n: usize,
    output: usize,
    scratch: usize,
    rotations: usize,
) -> Result<(), TransformError<E>> {
    if n == 0 || !n.is_multiple_of(4) {
        return Err(TransformError::InvalidLength);
    }
    let full = n.checked_mul(2).ok_or(TransformError::SizeOverflow)?;
    if output != full || rotations != n / 2 || scratch > n / 2 {
        return Err(TransformError::LengthMismatch);
    }
    if scratch < n / 2 {
        return Err(TransformError::InsufficientScratch);
    }
    Ok(())
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Each pair writes two adjacent samples inside each checked quarter."
)]
fn synthesize<E>(
    bins: &[f32],
    output: &mut [f32],
    scratch: &mut [Complex32],
    rotations: &[Complex32],
    forward: impl FnOnce(&mut [Complex32]) -> Result<(), TransformError<E>>,
) -> Result<(), TransformError<E>> {
    let n = bins.len();
    validate(n, output.len(), scratch.len(), rotations.len())?;
    let half = n / 2;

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

#[cfg(kani)]
#[kani::proof]
fn inverse_dimensions() {
    let n: usize = kani::any();
    let out: usize = kani::any();
    let work: usize = kani::any();
    let rotations: usize = kani::any();
    let actual = validate::<()>(n, out, work, rotations);
    // Invert the length relations so no specification multiplication can wrap.
    let valid =
        n >= 4 && n & 3 == 0 && out & 1 == 0 && out / 2 == n && work == n / 2 && rotations == work;
    assert!(actual.is_ok() == valid);
    kani::cover!(actual.is_ok() && n == 1024, "long AAC transform");
    kani::cover!(actual == Err(TransformError::SizeOverflow), "2N overflows");
}

// Exercise the production entry point on every dimension up to and
// just beyond one complete four-bin frame. A failure after packing can
// change scratch. A dimension error cannot even invoke the callback.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(6)]
fn inverse_rejection_before_mutation() {
    let n = usize::from(kani::any::<u8>());
    let out = usize::from(kani::any::<u8>());
    let work = usize::from(kani::any::<u8>());
    let rotations = usize::from(kani::any::<u8>());
    kani::assume(n <= 5 && out <= 9 && work <= 3 && rotations <= 3);

    let mut output: [f32; 9] = kani::any();
    let mut scratch = [
        Complex32::new(kani::any(), kani::any()),
        Complex32::new(kani::any(), kani::any()),
        Complex32::new(kani::any(), kani::any()),
    ];
    let i = usize::from(kani::any::<u8>());
    let j = usize::from(kani::any::<u8>());
    kani::assume(i < 9 && j < 3);
    let before = output[i].to_bits();
    let bits = |z: Complex32| (z.re.to_bits(), z.im.to_bits());
    let saved = bits(scratch[j]);
    let mut called = false;
    let result = try_imdct_with_fft(
        &[1.0; 5][..n],
        &mut output[..out],
        &mut scratch[..work],
        &[Complex32::new(1.0, 0.0); 3][..rotations],
        |block| {
            called = true;
            block.fill(Complex32::new(42.0, -42.0));
            Err(7u8)
        },
    );
    let valid = (n, out, work, rotations) == (4, 8, 2, 2);
    assert!(called == valid);
    assert!(result.is_err());
    assert!(output[i].to_bits() == before);
    if valid {
        assert!(result == Err(TransformError::Backend(7)));
    } else {
        assert!(bits(scratch[j]) == saved);
    }
    kani::cover!(valid, "hardware failure after packing");
    kani::cover!(
        n == 4 && out == 8 && work == 3 && rotations == 2,
        "excess scratch rejected"
    );
}
