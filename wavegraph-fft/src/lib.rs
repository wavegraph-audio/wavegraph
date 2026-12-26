#![cfg_attr(not(feature = "std"), no_std)]

//! Fast Fourier transforms for audio analysis and synthesis.
//!
//! A forward transform takes `N` complex samples in time order and returns
//! `N` complex frequency bins. An inverse transform takes the bins back to
//! samples. This fork of [RustFFT](https://github.com/ejmahler/RustFFT)
//! supports both `f32` and `f64`, with or without `std`.
//!
//! # Reuse scratch space
//!
//! Use one [`FftPlanner`] to build the transforms before audio starts. A
//! plan owns its tables and can outlive the planner. [`Fft::process`] makes
//! its own scratch buffer. For repeated transforms, ask each plan how many
//! complex values it needs and call [`Fft::process_with_scratch`] instead.
//!
//! ```
//! use wavegraph_fft::{FftPlanner, num_complex::Complex};
//!
//! const N: usize = 1024;
//! let mut planner = FftPlanner::<f32>::new();
//! let forward = planner.plan_fft_forward(N);
//! let inverse = planner.plan_fft_inverse(N);
//!
//! // The plans run one at a time, so a single scratch buffer can serve
//! // both. The lengths count complex values, even for a real input signal.
//! let len = forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len());
//! let mut scratch = vec![Complex::default(); len];
//!
//! // One sine cycle takes four samples, or 12 kHz at a 48 kHz sample rate.
//! // The block contains N / 4 cycles, so the tone falls in bin N / 4.
//! let cycle = [0.0, 1.0, 0.0, -1.0];
//! let mut block: [_; N] = core::array::from_fn(|i| Complex::new(cycle[i % 4], 0.0));
//! forward.process_with_scratch(&mut block, &mut scratch);
//!
//! // A sine is the difference of two complex exponentials divided by 2i.
//! // Each matching exponential sums to N, giving -iN/2 and +iN/2.
//! let k = N / 4;
//! let peak = N as f32 / 2.0;
//! assert!((block[k].im + peak).abs() < 1e-3);
//! assert!((block[N - k].im - peak).abs() < 1e-3);
//!
//! // Neither direction applies a scale factor. Divide by N once after
//! // the inverse to get back the original samples.
//! inverse.process_with_scratch(&mut block, &mut scratch);
//! for (i, sample) in block.iter_mut().enumerate() {
//!     *sample /= N as f32;
//!     assert!((sample.re - cycle[i % 4]).abs() < 1e-5);
//!     assert!(sample.im.abs() < 1e-5);
//! }
//! ```
//!
//! To write the result to a separate buffer, use
//! [`Fft::process_outofplace_with_scratch`] if the plan may overwrite the
//! input, or [`Fft::process_immutable_with_scratch`] to preserve it. Each
//! operation has its own scratch length query.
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
//! [`FftPlannerScalar`] always selects scalar algorithms. To try a specific
//! [`algorithm`] directly, construct it with the length and direction. This
//! bypasses the planner's SIMD selection. For example, [`algorithm::Radix4`]
//! accepts power-of-two lengths.
//!
//! ```
//! use wavegraph_fft::{Fft, FftDirection, algorithm::Radix4, num_complex::Complex};
//!
//! // An impulse at sample zero has the same phase and gain in every bin.
//! let fft = Radix4::<f32>::new(4096, FftDirection::Forward);
//! let mut block = vec![Complex::default(); 4096];
//! block[0].re = 1.0;
//! fft.process(&mut block);
//! assert!(block.iter().all(|x| (x.re - 1.0).abs() < 1e-5 && x.im.abs() < 1e-5));
//! ```
//!
//! # Embedded builds
//!
//! Set `default-features = false` for a scalar `no_std` build. Plans own
//! tables in `alloc` and share inner transforms through [`Arc`](alloc::sync::Arc).
//! The target needs pointer-width atomics, and the application must supply a
//! global allocator. Create the plans and scratch buffers before the audio
//! callback. The planner can then be dropped to release its caches.
//!
//! # CPU features
//!
//! The default features are `std`, `avx`, `sse`, and `neon`. To use only
//! scalar algorithms on the host, disable the defaults and enable `std`.
//!
//! - On x86-64, the planner tries AVX with FMA (`avx`), then SSE4.1 (`sse`).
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
//! `+avx` and `+fma`. If no enabled backend is available, [`FftPlanner`]
//! falls back to scalar algorithms.

#[macro_use]
extern crate alloc;

#[cfg(all(test, not(feature = "std")))]
extern crate std;

pub use num_complex;
pub use num_traits;

#[macro_use]
mod common;

/// Individual FFT algorithms
pub mod algorithm;
mod array_utils;
#[cfg(any(
    all(target_arch = "x86_64", any(feature = "avx", feature = "sse")),
    all(target_arch = "aarch64", any(feature = "neon", wavegraph_fcma))
))]
mod cpu;
mod fft;
mod fft_cache;
mod fft_helper;
mod math_utils;
mod plan;
mod twiddles;

// Code shared by the SIMD backends: the `SimdVector` trait, the algorithms written against it, and
// the planner arithmetic that goes with them
#[macro_use]
mod simd;

pub use crate::fft::{Direction, Fft, FftDirection, FftNum, Length};
pub use crate::plan::{FftPlanner, FftPlannerScalar};

// Keep the same planner API on every target. When a backend is absent,
// the constructor reports it to the caller and no plan can be requested.
// The generic planner uses that result to try the next backend.
macro_rules! unavailable_planner {
    ($module:ident, $planner_module:ident, $planner:ident, $requirements:literal) => {
        mod $module {
            pub mod $planner_module {
                use crate::{Fft, FftDirection, FftNum};
                use alloc::sync::Arc;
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
                    pub fn plan_fft(&mut self, _len: usize, _direction: FftDirection) -> Arc<dyn Fft<T>> {
                        unreachable!("the backend is unavailable in this build")
                    }

                    /// Plans a forward transform of `len` samples.
                    pub fn plan_fft_forward(&mut self, len: usize) -> Arc<dyn Fft<T>> {
                        self.plan_fft(len, FftDirection::Forward)
                    }

                    /// Plans an inverse transform of `len` bins.
                    pub fn plan_fft_inverse(&mut self, len: usize) -> Arc<dyn Fft<T>> {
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

#[cfg(all(target_arch = "x86_64", feature = "avx"))]
mod avx;
#[cfg(not(all(target_arch = "x86_64", feature = "avx")))]
unavailable_planner!(
    avx,
    avx_planner,
    FftPlannerAvx,
    "Plans FFTs for x86-64 CPUs with AVX and FMA. Requires the `avx` feature."
);
pub use self::avx::avx_planner::FftPlannerAvx;

#[cfg(all(target_arch = "x86_64", feature = "sse"))]
mod sse;
#[cfg(not(all(target_arch = "x86_64", feature = "sse")))]
unavailable_planner!(
    sse,
    sse_planner,
    FftPlannerSse,
    "Plans FFTs for x86-64 CPUs with SSE4.1. Requires the `sse` feature."
);
pub use self::sse::sse_planner::FftPlannerSse;

#[cfg(all(target_arch = "aarch64", feature = "neon"))]
mod neon;
#[cfg(not(all(target_arch = "aarch64", feature = "neon")))]
unavailable_planner!(
    neon,
    neon_planner,
    FftPlannerNeon,
    "Plans FFTs for AArch64 CPUs with Neon. Requires the `neon` feature."
);
pub use self::neon::neon_planner::FftPlannerNeon;

#[cfg(wavegraph_fcma)]
mod fcma;
#[cfg(not(wavegraph_fcma))]
unavailable_planner!(
    fcma,
    fcma_planner,
    FftPlannerFcma,
    "Plans FFTs for AArch64 CPUs with FCMA. Requires Rust 1.102 or later and the `fcma` feature."
);
pub use self::fcma::fcma_planner::FftPlannerFcma;

#[cfg(all(target_arch = "wasm32", feature = "wasm_simd"))]
mod wasm_simd;
#[cfg(not(all(target_arch = "wasm32", feature = "wasm_simd")))]
unavailable_planner!(
    wasm_simd,
    wasm_simd_planner,
    FftPlannerWasmSimd,
    "Plans FFTs for WebAssembly with fixed-width SIMD. Requires the `wasm_simd` feature."
);
pub use self::wasm_simd::wasm_simd_planner::FftPlannerWasmSimd;

#[cfg(test)]
mod test_utils;
