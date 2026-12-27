//! Windows for a frame of 2N samples with a hop of N.
//!
//! A DCT-IV followed by its transpose multiplies by N/2. A sample appears
//! in two frames, each weighted once at analysis and once at synthesis.
//! Its combined gain is therefore
//!
//! ```text
//! gain[n] = (N/2) (w[n]^2 + w[n+N]^2).
//! ```
//!
//! Symmetry cancels the reflected samples. For the sine and Vorbis shapes,
//! the two squared weights sum to one (the Princen-Bradley condition).
//! Multiplying both windows by sqrt(2/N) gives unit gain. For a constant
//! window of ones, the sum is two and the factor becomes sqrt(1/N).

#[cfg(feature = "alloc")]
use crate::TransformError;
use crate::dct::DctNum;
#[cfg(feature = "alloc")]
use alloc::vec::Vec;

/// Shape applied before folding and after unfolding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Window {
    /// Uniform weighting.
    Rectangular,
    /// Half a sine cycle, as in a normal long MP3 block.
    Sine,
    /// The equal-block-size Vorbis window.
    Vorbis,
}

impl Window {
    /// Writes the unscaled window to a caller-provided frame of 2N samples.
    pub fn fill<T: DctNum>(self, frame: &mut [T]) {
        self.write(frame, false);
    }

    /// Writes a window normalized for unit gain with 50% overlap. Use the
    /// same values for analysis and synthesis.
    pub fn fill_invertible<T: DctNum>(self, frame: &mut [T]) {
        self.write(frame, true);
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "Window phases use f64, exact for sample indices below 2^53."
    )]
    fn write<T: DctNum>(self, frame: &mut [T], normalize: bool) {
        if frame.is_empty() {
            return;
        }

        // Express the scale in terms of the full frame length 2N.
        let len = frame.len() as f64;
        let scale = match (normalize, self) {
            (false, _) => 1.0,
            (true, Self::Rectangular) => num_traits::Float::sqrt(2.0 / len),
            (true, _) => num_traits::Float::sqrt(4.0 / len),
        };

        // A hop of N samples shifts the angle by pi/2. Thus the sine shape pairs
        // sin(a) with cos(a). For Vorbis, the two inner angles also
        // sum to pi/2 because sin(a)^2 + cos(a)^2 = 1.
        let step = core::f64::consts::PI / len;
        for (i, w) in frame.iter_mut().enumerate() {
            let angle = step * (i as f64 + 0.5);
            let value = match self {
                Self::Rectangular => 1.0,
                Self::Sine => num_traits::Float::sin(angle),
                Self::Vorbis => {
                    let s = num_traits::Float::sin(angle);
                    num_traits::Float::sin(core::f64::consts::FRAC_PI_2 * s * s)
                }
            };
            *w = T::from_f64(value * scale).expect("window weight fits the transform scalar");
        }
    }

    #[cfg(feature = "alloc")]
    fn samples<T: DctNum>(self, len: usize, normalize: bool) -> Result<Vec<T>, TransformError> {
        let mut frame = vec![T::zero(); crate::dct::storage::<T>(len)?];
        self.write(&mut frame, normalize);
        Ok(frame)
    }
}

/// Returns a sine window of `len` samples.
///
/// # Errors
///
/// Returns [`TransformError::SizeOverflow`] if the window cannot fit in a slice.
#[cfg(feature = "alloc")]
pub fn mp3<T: DctNum>(len: usize) -> Result<Vec<T>, TransformError> {
    Window::Sine.samples(len, false)
}

/// Returns a sine window scaled for overlap-add reconstruction.
///
/// # Errors
///
/// Returns [`TransformError::SizeOverflow`] if the window cannot fit in a slice.
#[cfg(feature = "alloc")]
pub fn mp3_invertible<T: DctNum>(len: usize) -> Result<Vec<T>, TransformError> {
    Window::Sine.samples(len, true)
}

/// Returns a Vorbis window of `len` samples.
///
/// # Errors
///
/// Returns [`TransformError::SizeOverflow`] if the window cannot fit in a slice.
#[cfg(feature = "alloc")]
pub fn vorbis<T: DctNum>(len: usize) -> Result<Vec<T>, TransformError> {
    Window::Vorbis.samples(len, false)
}

/// Returns a Vorbis window scaled for overlap-add reconstruction.
///
/// # Errors
///
/// Returns [`TransformError::SizeOverflow`] if the window cannot fit in a slice.
#[cfg(feature = "alloc")]
pub fn vorbis_invertible<T: DctNum>(len: usize) -> Result<Vec<T>, TransformError> {
    Window::Vorbis.samples(len, true)
}

/// Returns a rectangular window of ones.
///
/// # Errors
///
/// Returns [`TransformError::SizeOverflow`] if the window cannot fit in a slice.
#[cfg(feature = "alloc")]
pub fn one<T: DctNum>(len: usize) -> Result<Vec<T>, TransformError> {
    Window::Rectangular.samples(len, false)
}

/// Returns a rectangular window scaled for overlap-add reconstruction.
///
/// # Errors
///
/// Returns [`TransformError::SizeOverflow`] if the window cannot fit in a slice.
#[cfg(feature = "alloc")]
pub fn invertible<T: DctNum>(len: usize) -> Result<Vec<T>, TransformError> {
    Window::Rectangular.samples(len, true)
}
