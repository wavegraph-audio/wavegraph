//! Reconstruct one pluck band from the initial conditions of its harmonics.
//! The build script checks this same recurrence against direct cosine sums.

/// Add each partial to a fresh period of at most 224 ticks. The parameters
/// are its initial displacement, backward difference, and stiffness.
#[inline(never)]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The build checks every sample of each finite pluck against the cosine sum."
)]
pub(crate) fn excite(samples: &mut [f32], partials: &[[f32; 3]]) {
    samples.fill(0.);
    for &[mut x, mut delta, stiffness] in partials {
        // For a sinusoid x with angular step w radians per tick, the cosine
        // addition formula gives x[n+1] + x[n-1] = 2 cos(w) x[n]. Subtract
        // 2 x[n] to get the change of delta[n] = x[n] - x[n-1]. Its factor
        // is 2 cos(w) - 2 = -4 sin²(w/2), the negative of stiffness.
        // Accumulating differences avoids rounding 2 cos(w) close to 2.
        for sample in &mut *samples {
            *sample += x;
            delta -= stiffness * x;
            x += delta;
        }
    }
}
