//! Shared dispatch for fixed-size, 128-bit SIMD butterflies.
//!
//! Rust can inline a target-feature helper into another function with the
//! same features, but a safe trait implementation cannot require extra CPU
//! features of its caller. Keep the transition at the three entry points
//! below. Each concrete butterfly checks its instruction set in its
//! constructor, before any operation that uses it. Wasm SIMD is validated by
//! the engine at module load time and requires no unsafe dispatch.

use super::simd_vector::SimdVector;
use core::any::{TypeId, type_name};

// Fixed plans can bypass the planner. Check the vector's instruction
// set even in release builds, then verify the scalar slice type before
// any kernel can reinterpret it as the vector's sample type.
pub(crate) fn check_kernel<T: 'static, V: SimdVector>() {
    V::detect();
    assert!(
        TypeId::of::<T>() == TypeId::of::<V::ScalarType>(),
        "Wrong float type, must be {}",
        type_name::<V::ScalarType>()
    );
}

// A vector holds two complex samples. Put corresponding samples of
// two adjacent blocks in the low and high halves of each new vector.
// Each backend supplies its own half-vector shuffles at the call site.
macro_rules! interleave_complex_f32 {
    ($input:ident, $offset:literal, { $($idx:literal),* }) => {
        [$(
            extract_lo_lo_f32($input[$idx], $input[$idx + $offset]),
            extract_hi_hi_f32($input[$idx], $input[$idx + $offset]),
        )*]
    };
}

// Invert the transpose. Adjacent vectors hold consecutive samples,
// so gather their low halves for block one and high halves for block two.
macro_rules! separate_interleaved_complex_f32 {
    ($input:ident, { $($idx:literal),* }) => {
        [
            $(extract_lo_lo_f32($input[$idx], $input[$idx + 1]),)*
            $(extract_hi_hi_f32($input[$idx], $input[$idx + 1]),)*
        ]
    };
}
pub(crate) use {interleave_complex_f32, separate_interleaved_complex_f32};

// Each f32 lane pair can process two independent transforms. The last block
// of an odd batch follows the same single-block path as an isolated input.
// f64 and the SSE length-16 f32 kernel use just one block per call.
macro_rules! butterfly {
    (@immutable paired, $this:ident, $input:ident, $output:ident) => {
        $crate::fft_helper::fft_helper_immut_unroll2x(
            $input, $output, $this.len(),
            #[inline(always)] |input, output| $this.perform_parallel_fft_contiguous(DoubleBuf { input, output }),
            #[inline(always)] |input, output| $this.perform_fft_contiguous(DoubleBuf { input, output }),
        )
    };
    (@immutable single, $this:ident, $input:ident, $output:ident) => {
        $crate::fft_helper::fft_helper_immut(
            $input, $output, &mut [], $this.len(), 0, #[inline(always)] |input, output, _| {
                $this.perform_fft_contiguous(DoubleBuf { input, output });
                Ok(())
            },
        )
    };
    (@inplace paired, $this:ident, $buffer:ident) => {
        $crate::fft_helper::fft_helper_inplace_unroll2x(
            $buffer, $this.len(),
            #[inline(always)] |chunk| $this.perform_parallel_fft_contiguous(chunk),
            #[inline(always)] |chunk| $this.perform_fft_contiguous(chunk),
        )
    };
    (@inplace single, $this:ident, $buffer:ident) => {
        $crate::fft_helper::fft_helper_inplace(
            $buffer, &mut [], $this.len(), 0, #[inline(always)] |chunk, _| {
                $this.perform_fft_contiguous(chunk);
                Ok(())
            },
        )
    };
    ($features:literal, $batch:ident, $name:ident, $len:expr, $($direction:ident).+ $(,)?) => {
        impl<T: FftNum> $name<T> {
            #[target_feature(enable = $features)]
            fn immutable(
                &self, input: &[Complex<T>], output: &mut [Complex<T>],
            ) -> Result<(), $crate::TransformError> {
                let input = $crate::array_utils::workaround_transmute(input);
                let output = $crate::array_utils::workaround_transmute_mut(output);
                butterfly!(@immutable $batch, self, input, output)
            }

            #[target_feature(enable = $features)]
            fn inplace(&self, buffer: &mut [Complex<T>]) -> Result<(), $crate::TransformError> {
                let buffer = $crate::array_utils::workaround_transmute_mut(buffer);
                butterfly!(@inplace $batch, self, buffer)
            }
        }

        impl<T: FftNum> Fft<T> for $name<T> {
            fn process_immutable_with_scratch(
                &self, input: &[Complex<T>], output: &mut [Complex<T>], _scratch: &mut [Complex<T>],
            ) -> Result<(), $crate::TransformError> {
                // SAFETY: new checks the CPU before constructing this private plan.
                #[cfg(not(target_arch = "wasm32"))]
                unsafe { self.immutable(input, output) }
                #[cfg(target_arch = "wasm32")]
                self.immutable(input, output)
            }

            fn process_outofplace_with_scratch(
                &self, input: &mut [Complex<T>], output: &mut [Complex<T>], scratch: &mut [Complex<T>],
            ) -> Result<(), $crate::TransformError> {
                self.process_immutable_with_scratch(input, output, scratch)
            }

            fn process_with_scratch(
                &self, buffer: &mut [Complex<T>], _scratch: &mut [Complex<T>],
            ) -> Result<(), $crate::TransformError> {
                // SAFETY: new checks the CPU before constructing this private plan.
                #[cfg(not(target_arch = "wasm32"))]
                unsafe { self.inplace(buffer) }
                #[cfg(target_arch = "wasm32")]
                self.inplace(buffer)
            }

            fn get_inplace_scratch_len(&self) -> usize { 0 }
            fn get_outofplace_scratch_len(&self) -> usize { 0 }
            fn get_immutable_scratch_len(&self) -> usize { 0 }
        }

        impl<T> Length for $name<T> {
            #[inline(always)]
            fn len(&self) -> usize { $len }
        }

        impl<T> Direction for $name<T> {
            #[inline(always)]
            fn fft_direction(&self) -> FftDirection { self.$($direction).+ }
        }
    };
}
pub(crate) use butterfly;

macro_rules! parallel {
    ($name:ident, $vector:ty, $len:literal) => {
        impl ParallelFft<$vector, $len> for $name {
            #[inline(always)]
            fn parallel_fft(&self, data: [$vector; $len]) -> [$vector; $len] {
                // SAFETY: all constructors check this backend's target features.
                #[cfg(not(target_arch = "wasm32"))]
                unsafe {
                    self.transform(data)
                }
                #[cfg(target_arch = "wasm32")]
                self.transform(data)
            }
        }
    };
}
pub(crate) use parallel;

// The test harness cannot call target-feature functions directly. Exercise
// individual kernels under the same instruction checks as the planner.
#[cfg(all(test, not(target_arch = "wasm32")))]
macro_rules! test_kernel {
    (sse41, $body:block) => { test_kernel!(@run sse41, "sse4.1", $body) };
    (neon, $body:block) => { test_kernel!(@run neon, "neon", $body) };
    (fcma, $body:block) => { test_kernel!(@run fcma, "neon,fcma", $body) };
    (@run $check:ident, $features:literal, $body:block) => {{
        #[target_feature(enable = $features)]
        fn run() $body

        if $crate::cpu::$check() {
            // SAFETY: the match arms above pair each check with its features.
            unsafe { run() }
        }
    }};
}
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use test_kernel;
