//! Instruction checks shared by planners and individual butterflies.
//!
//! With `std`, Rust checks both the processor and OS support at runtime.
//! Without it, only use instructions guaranteed by the compilation target.
//! A Cargo feature alone cannot establish that an intrinsic is safe to call.

// Kernel unit tests run on the host and call the SIMD constructors directly.
// Integration tests exercise the library with the selected dispatch policy.
#[cfg(all(any(feature = "std", test), target_arch = "aarch64"))]
use std::arch::is_aarch64_feature_detected as detect;
#[cfg(all(any(feature = "std", test), target_arch = "x86_64"))]
use std::arch::is_x86_feature_detected as detect;

#[cfg(not(any(feature = "std", test)))]
macro_rules! detect {
    ($feature:literal) => {
        cfg!(target_feature = $feature)
    };
}

#[cfg(all(target_arch = "x86_64", feature = "avx"))]
#[inline]
pub(crate) fn avx_fma() -> bool {
    detect!("avx") && detect!("fma")
}

#[cfg(all(target_arch = "x86_64", feature = "avx"))]
#[inline]
pub(crate) fn avx2() -> bool {
    detect!("avx2")
}

#[cfg(all(target_arch = "x86_64", feature = "sse"))]
#[inline]
pub(crate) fn sse41() -> bool {
    detect!("sse4.1")
}

#[cfg(target_arch = "aarch64")]
#[inline]
pub(crate) fn neon() -> bool {
    detect!("neon")
}

#[cfg(all(target_arch = "aarch64", feature = "fcma"))]
#[inline]
pub(crate) fn fcma() -> bool {
    neon() && detect!("fcma")
}
