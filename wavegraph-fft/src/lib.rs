#![cfg_attr(not(feature = "std"), no_std)]
#![deny(unsafe_code)]

//! Fast Fourier transforms for audio analysis and synthesis.
//!
//! A forward transform takes `N` complex samples in time order and returns
//! `N` complex frequency bins. An inverse transform takes the bins back to
//! samples. This fork of [RustFFT](https://github.com/ejmahler/RustFFT)
//! supports both `f32` and `f64`, with or without `std`.
//!
//! For real samples, [`RealFft`] computes the nonredundant spectrum with
//! a half-length complex FFT. Power-of-two real and complex plans can
//! share a read-only [`TwiddleTable`] across sizes, channels, and directions.
//!
//! Enable `ac791n` for explicit, fallible hardware transforms on the
//! FM-1. The board driver owns the shared FFT and vector peripheral.
//!
//! Enable `dct` for cosine and sine transforms, or `mdct` for those
//! transforms plus windowed, overlapping audio blocks. Both features
//! support caller-owned storage. Add `alloc` for automatic planning.
//!
//! # Choose a memory model
//!
//! - Without default features, [`algorithm::Radix2`] handles powers of two
//!   using a caller-owned table. The [`algorithm::butterflies`] also work
//!   without an allocator or atomic pointers.
//! - Enable `alloc` for the general `FftPlanner` and arbitrary lengths.
//!   Construct plans and allocate scratch before starting audio.
//! - The default `std` build adds runtime CPU detection. All optional SIMD
//!   planners include `alloc`.
//!
//! All builds expose [`Fft::process_with_scratch`]. For a particular
//! transform, [`Fft::get_inplace_scratch_len`] counts the complex values to
//! reserve in addition to the signal and the plan's own tables.
//!
//! # Read the spectrum
//!
//! At `fs` samples per second, a block lasts `N / fs` seconds. Bin `k`
//! measures `k` cycles over that interval, so neighboring bins differ by
//! `fs / N` Hz. The forward transform sums each sample `x[n]` multiplied by
//! `exp(-i * 2 * pi * k * n / N)`. The inverse uses the opposite sign.
//! To distribute the round-trip scale equally, divide each transform's
//! output by `sqrt(N)`.
//!
//! Bin 0 holds the sum of the samples (DC). The positive frequencies follow.
//! Bins above `N / 2` represent negative frequencies `(k - N) * fs / N` Hz.
//! For even `N`, bin `N / 2` is the Nyquist frequency. A real input gives
//! conjugate pairs at nonzero bins `k` and `N - k`. Keep that symmetry and
//! leave DC and Nyquist real to get a real waveform back.
//!
//! # Choose a transform length
//!
//! The planner accepts any positive length, including primes. If the length
//! can vary, benchmark nearby choices on the target CPU. Small prime factors
//! often help. For example, AVX can split 5,184 into groups of two and three
//! (`2^6 * 3^4`), while 5,183 factors into the larger primes 71 and 73.
//! Changing the length also changes the bin spacing and block duration.
//!
//! # Embedded builds
//!
//! Use `default-features = false` to omit the allocator. For a 1024-point
//! complex `f32` FFT, the signal occupies 8 KiB. The table occupies 4 KiB
//! and can serve both analysis and synthesis.
//!
//! ```
//! use wavegraph_fft::{FftDirection, algorithm::Radix2, num_complex::Complex32};
//!
//! const N: usize = 1024;
//! let mut roots = [Complex32::default(); N / 2];
//! let forward = Radix2::new(N, FftDirection::Forward, &mut roots).expect("valid FFT");
//! let inverse = forward.with_direction(FftDirection::Inverse);
//!
//! // An impulse at sample zero has the same phase and gain in every bin.
//! let mut block = [Complex32::default(); N];
//! block[0].re = 1.0;
//! forward.process(&mut block).expect("valid transform dimensions");
//! assert!(block.iter().all(|x| x.re == 1.0 && x.im == 0.0));
//!
//! // Neither direction normalizes. The inverse sums all N unit bins.
//! inverse.process(&mut block).expect("valid transform dimensions");
//! assert_eq!(block[0].re, N as f32);
//! ```
//!
//! To keep the general planner without `std`, also set `features = ["alloc"]`.
//! Those plans own tables and share inner transforms through `Arc`. The
//! target needs pointer-width atomics and a global allocator. Once the
//! plans are ready, drop the planner to release its caches.
//!
//! # CPU features
//!
//! The default features are `std`, `avx`, `sse`, and `neon`. To use only
//! scalar algorithms on the host, disable the defaults and enable `std`.
//!
//! - On x86-64, the planner tries AVX with FMA (`avx`), then SSE4.1 (`sse`).
//!   Targets without baseline SSE, such as `x86_64-unknown-none`, use the
//!   scalar planner even when both Cargo features are enabled.
//! - On AArch64, it tries complex multiply-accumulate instructions (`fcma`)
//!   before Neon (`neon`). Compilers older than Rust 1.102 skip FCMA even
//!   when its Cargo feature is enabled. A direct request for that planner
//!   then returns `Err(())`.
//! - On `wasm32`, enable `wasm_simd` only if the runtime supports fixed-width
//!   SIMD. This choice is made at compile time.
//!
//! With `std`, the planner checks native CPU features at runtime. Without
//! `std`, an enabled native backend also needs the corresponding target
//! features at compile time. For example, the `avx` backend needs both
//! `+avx` and `+fma`. If no enabled backend is available, `FftPlanner`
//! falls back to scalar algorithms.

#[cfg(feature = "alloc")]
#[macro_use]
extern crate alloc;

#[cfg(all(test, not(feature = "std")))]
extern crate std;

pub use num_complex;
pub use num_traits;

#[cfg(feature = "alloc")]
#[macro_use]
mod common;

#[cfg(feature = "ac791n")]
pub mod ac791n;
/// Individual FFT algorithms
#[forbid(unsafe_code)]
pub mod algorithm;
mod array_utils;
#[cfg(any(
    wavegraph_avx,
    wavegraph_sse,
    all(target_arch = "aarch64", any(feature = "neon", wavegraph_fcma))
))]
mod cpu;
#[cfg(feature = "dct")]
pub mod dct;
#[cfg(feature = "dct")]
pub mod dst;
mod error;
mod forward;
pub use forward::{ForwardFft, ForwardPlans};
mod fft;
pub use error::TransformError;

/// Immutable plans produced by the allocating planners can cross threads.
/// Local transform implementations need neither auto trait.
#[cfg(feature = "alloc")]
pub type SharedFft<T> = alloc::sync::Arc<dyn Fft<T> + Send + Sync>;
#[cfg(feature = "alloc")]
mod fft_cache;
mod fft_helper;
#[cfg(feature = "alloc")]
mod math_utils;
#[cfg(feature = "mdct")]
pub mod mdct;
mod packed;
#[cfg(feature = "alloc")]
mod plan;
#[cfg(kani)]
mod proofs;
mod real;
mod table;
mod twiddles;

pub use packed::{PackedRealFft, PackedRealPlan};
pub use real::{RealFft, RealFftError};
pub use table::TwiddleTable;

// Code shared by the SIMD backends: the `SimdVector` trait, the algorithms written against it, and
// the planner arithmetic that goes with them
#[cfg(feature = "alloc")]
#[macro_use]
#[forbid(unsafe_code)]
mod simd;

pub use crate::fft::{Direction, Fft, FftDirection, FftNum, Length};
#[cfg(feature = "alloc")]
pub use crate::plan::{FftPlanner, FftPlannerScalar};

// Keep the same planner API on every target. When a backend is absent,
// the constructor reports it to the caller and no plan can be requested.
// The generic planner uses that result to try the next backend.
#[cfg(feature = "alloc")]
macro_rules! unavailable_planner {
    ($module:ident, $planner_module:ident, $planner:ident, $requirements:literal) => {
        mod $module {
            pub mod $planner_module {
                use crate::{FftDirection, FftNum};
                use core::marker::PhantomData;

                #[doc = $requirements]
                ///
                /// This build omits the backend. Use [`crate::FftPlanner`]
                /// to select an available backend automatically.
                pub struct $planner<T: FftNum> {
                    _phantom: PhantomData<T>,
                }

                impl<T: FftNum> $planner<T> {
                    /// Checks whether this backend is available.
                    ///
                    /// # Errors
                    ///
                    /// Returns `Err(())` when the target, crate features,
                    /// or CPU do not support this backend.
                    #[allow(
                        clippy::result_unit_err,
                        reason = "All SIMD planners report a single unavailable case through the RustFFT API."
                    )]
                    pub fn new() -> Result<Self, ()> {
                        Err(())
                    }

                    /// Plans a transform of `len` samples in the given direction.
                    ///
                    /// # Errors
                    /// Returns an error for an unrepresentable plan size.
                    pub fn plan_fft(&mut self, _len: usize, _direction: FftDirection) -> Result<crate::SharedFft<T>, crate::TransformError> {
                        Err(crate::TransformError::UnsupportedLength)
                    }

                    /// Plans a forward transform of `len` samples.
                    ///
                    /// # Errors
                    /// Returns an error for an unrepresentable plan size.
                    pub fn plan_fft_forward(&mut self, len: usize) -> Result<crate::SharedFft<T>, crate::TransformError> {
                        self.plan_fft(len, FftDirection::Forward)
                    }

                    /// Plans an inverse transform of `len` bins.
                    ///
                    /// # Errors
                    /// Returns an error for an unrepresentable plan size.
                    pub fn plan_fft_inverse(&mut self, len: usize) -> Result<crate::SharedFft<T>, crate::TransformError> {
                        self.plan_fft(len, FftDirection::Inverse)
                    }
                }

                #[test]
                fn disabled_backend_declines_planning() {
                    assert!($planner::<f32>::new().is_err());
                    assert!($planner::<f64>::new().is_err());
                }
            }
        }
    };
}

#[cfg(wavegraph_avx)]
#[allow(
    unsafe_code,
    reason = "dispatch to native functions after CPU detection"
)]
mod avx;
#[cfg(all(feature = "alloc", not(wavegraph_avx)))]
unavailable_planner!(
    avx,
    avx_planner,
    FftPlannerAvx,
    "Plans FFTs for x86-64 CPUs with AVX and FMA. Requires the `avx` feature."
);
#[cfg(feature = "alloc")]
pub use self::avx::avx_planner::FftPlannerAvx;

#[cfg(wavegraph_sse)]
#[allow(
    unsafe_code,
    reason = "dispatch to native functions after CPU detection"
)]
mod sse;
#[cfg(all(feature = "alloc", not(wavegraph_sse)))]
unavailable_planner!(
    sse,
    sse_planner,
    FftPlannerSse,
    "Plans FFTs for x86-64 CPUs with SSE4.1. Requires the `sse` feature."
);
#[cfg(feature = "alloc")]
pub use self::sse::sse_planner::FftPlannerSse;

#[cfg(all(target_arch = "aarch64", feature = "neon"))]
#[allow(
    unsafe_code,
    reason = "dispatch to native functions after CPU detection"
)]
mod neon;
#[cfg(all(feature = "alloc", not(all(target_arch = "aarch64", feature = "neon"))))]
unavailable_planner!(
    neon,
    neon_planner,
    FftPlannerNeon,
    "Plans FFTs for AArch64 CPUs with Neon. Requires the `neon` feature."
);
#[cfg(feature = "alloc")]
pub use self::neon::neon_planner::FftPlannerNeon;

#[cfg(wavegraph_fcma)]
#[allow(
    unsafe_code,
    reason = "dispatch to native functions after CPU detection"
)]
mod fcma;
#[cfg(all(feature = "alloc", not(wavegraph_fcma)))]
unavailable_planner!(
    fcma,
    fcma_planner,
    FftPlannerFcma,
    "Plans FFTs for AArch64 CPUs with FCMA. Requires Rust 1.102 or later and the `fcma` feature."
);
#[cfg(feature = "alloc")]
pub use self::fcma::fcma_planner::FftPlannerFcma;

#[cfg(all(target_arch = "wasm32", feature = "wasm_simd"))]
mod wasm_simd;
#[cfg(all(
    feature = "alloc",
    not(all(target_arch = "wasm32", feature = "wasm_simd"))
))]
unavailable_planner!(
    wasm_simd,
    wasm_simd_planner,
    FftPlannerWasmSimd,
    "Plans FFTs for WebAssembly with fixed-width SIMD. Requires the `wasm_simd` feature."
);
#[cfg(feature = "alloc")]
pub use self::wasm_simd::wasm_simd_planner::FftPlannerWasmSimd;

#[cfg(all(test, feature = "alloc"))]
mod test_utils;
