pub mod simd_array;

pub mod simd_bluesteins;
pub mod simd_mul_slice;
pub mod simd_raders;
pub mod simd_radix4;
pub mod simd_radixn;
#[macro_use]
pub mod simd_vector;
pub mod parallel_fft;
pub mod simd_transpose;

#[cfg(any(
    wavegraph_sse,
    all(target_arch = "aarch64", feature = "neon"),
    wavegraph_fcma,
    all(target_arch = "wasm32", feature = "wasm_simd"),
))]
pub(crate) mod butterfly;
#[cfg(any(
    wavegraph_sse,
    all(target_arch = "aarch64", feature = "neon"),
    wavegraph_fcma,
))]
pub(crate) mod native;
#[cfg(any(
    wavegraph_sse,
    all(target_arch = "aarch64", feature = "neon"),
    wavegraph_fcma,
    all(target_arch = "wasm32", feature = "wasm_simd"),
))]
pub(crate) mod planner;
#[cfg(any(
    wavegraph_sse,
    all(target_arch = "aarch64", feature = "neon"),
    wavegraph_fcma,
    all(target_arch = "wasm32", feature = "wasm_simd"),
))]
pub(crate) mod prime;
