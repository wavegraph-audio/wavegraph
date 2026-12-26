//! Validate real transforms in one binary so the planned DCT and MDCT
//! tests share the same monomorphized FFT kernels.

mod borrowed;
mod fixed;
#[cfg(feature = "mdct")]
mod mdct;
#[cfg(feature = "alloc")]
mod planned;
#[cfg(feature = "mdct")]
mod unwindowed;
