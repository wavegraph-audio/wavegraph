//! 1,024-frame analysis with 256-frame output hops.

/// Number of stereo frames in one Fourier transform.
pub const WINDOW: usize = 1024;

// Compile the same algorithm for each fixed storage layout. Keeping the
// dimensions private to the profile rules out mismatched FFT and PCM sizes.
#[path = "engine.rs"]
mod engine;
pub use engine::{BINS, HOP, INPUT_FRAMES, Input, MARGIN, PhaseVocoder, Software, Workspace};
