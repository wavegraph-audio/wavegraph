//! Native arithmetic for the 128-bit vector traits.
//!
//! A safe trait method cannot require target features from its caller.
//! Instead it takes the backend's private witness. Pair that type with
//! the features it guarantees here, once per backend. Rust 1.101 can
//! inline the specialized function into the surrounding FFT kernel.
//! The operation itself is compiled with unsafe code forbidden.

macro_rules! native_ops {
    (sse; $($ops:tt)*) => {
        $crate::simd::native::native_ops!(@impl $crate::sse::sse_vector::Isa, "sse4.1"; $($ops)*);
    };
    (neon; $($ops:tt)*) => {
        $crate::simd::native::native_ops!(@impl $crate::neon::neon_vector::Isa, "neon"; $($ops)*);
    };
    (fcma; $($ops:tt)*) => {
        $crate::simd::native::native_ops!(@impl $crate::fcma::fcma_vector::Isa, "neon,fcma"; $($ops)*);
    };
    (@impl $isa:path, $features:literal; $(
        fn $name:ident($($arg:ident: $ty:ty),*) -> $out:ty $body:block
    )+) => {$(
        #[inline(always)]
        fn $name(_: $isa, $($arg: $ty),*) -> $out {
            #[forbid(unsafe_code)]
            #[inline(always)]
            #[target_feature(enable = $features)]
            fn apply($($arg: $ty),*) -> $out $body

            // SAFETY: Only the backend that checked these features
            // can construct the witness passed to this method.
            unsafe { apply($($arg),*) }
        }
    )+};
}
pub(crate) use native_ops;
