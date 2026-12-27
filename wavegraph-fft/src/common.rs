//! Shared implementations for algorithms assembled by a planner.

pub(crate) use crate::FftNum;

macro_rules! boilerplate_fft_oop {
    ($struct_name:ident, $len_fn:expr) => {
        impl<T: FftNum> Fft<T> for $struct_name<T> {
            fn process_immutable_with_scratch(
                &self,
                input: &[Complex<T>],
                output: &mut [Complex<T>],
                scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                crate::fft_helper::fft_helper_immut(
                    input,
                    output,
                    scratch,
                    self.len(),
                    self.get_immutable_scratch_len(),
                    |in_chunk, out_chunk, scratch| {
                        self.perform_fft_immut(in_chunk, out_chunk, scratch)
                    },
                )
            }
            fn process_outofplace_with_scratch(
                &self,
                input: &mut [Complex<T>],
                output: &mut [Complex<T>],
                scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                crate::fft_helper::fft_helper_outofplace(
                    input,
                    output,
                    scratch,
                    self.len(),
                    self.get_outofplace_scratch_len(),
                    |in_chunk, out_chunk, scratch| {
                        self.perform_fft_out_of_place(in_chunk, out_chunk, scratch)
                    },
                )
            }
            fn process_with_scratch(
                &self,
                buffer: &mut [Complex<T>],
                scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                crate::fft_helper::fft_helper_inplace(
                    buffer,
                    scratch,
                    self.len(),
                    self.get_inplace_scratch_len(),
                    |chunk, scratch| {
                        let (self_scratch, inner_scratch) = scratch.split_at_mut(self.len());
                        self.perform_fft_out_of_place(chunk, self_scratch, inner_scratch)?;
                        chunk.copy_from_slice(self_scratch);
                        Ok(())
                    },
                )
            }
            #[inline(always)]
            fn get_inplace_scratch_len(&self) -> usize {
                self.inplace_scratch_len()
            }
            #[inline(always)]
            fn get_outofplace_scratch_len(&self) -> usize {
                self.outofplace_scratch_len()
            }
            #[inline(always)]
            fn get_immutable_scratch_len(&self) -> usize {
                self.immut_scratch_len()
            }
        }
        impl<T> Length for $struct_name<T> {
            #[inline(always)]
            fn len(&self) -> usize {
                $len_fn(self)
            }
        }
        impl<T> Direction for $struct_name<T> {
            #[inline(always)]
            fn fft_direction(&self) -> FftDirection {
                self.direction
            }
        }
    };
}

macro_rules! boilerplate_fft {
    ($struct_name:ident, $len_fn:expr, $inplace_scratch_len_fn:expr, $out_of_place_scratch_len_fn:expr, $immut_scratch_len:expr) => {
        impl<T: FftNum> Fft<T> for $struct_name<T> {
            fn process_immutable_with_scratch(
                &self,
                input: &[Complex<T>],
                output: &mut [Complex<T>],
                scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                crate::fft_helper::fft_helper_immut(
                    input,
                    output,
                    scratch,
                    self.len(),
                    self.get_immutable_scratch_len(),
                    |in_chunk, out_chunk, scratch| {
                        self.perform_fft_immut(in_chunk, out_chunk, scratch)
                    },
                )
            }

            fn process_outofplace_with_scratch(
                &self,
                input: &mut [Complex<T>],
                output: &mut [Complex<T>],
                scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                crate::fft_helper::fft_helper_outofplace(
                    input,
                    output,
                    scratch,
                    self.len(),
                    self.get_outofplace_scratch_len(),
                    |in_chunk, out_chunk, scratch| {
                        self.perform_fft_out_of_place(in_chunk, out_chunk, scratch)
                    },
                )
            }
            fn process_with_scratch(
                &self,
                buffer: &mut [Complex<T>],
                scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                crate::fft_helper::fft_helper_inplace(
                    buffer,
                    scratch,
                    self.len(),
                    self.get_inplace_scratch_len(),
                    |chunk, scratch| self.perform_fft_inplace(chunk, scratch),
                )
            }
            #[inline(always)]
            fn get_inplace_scratch_len(&self) -> usize {
                $inplace_scratch_len_fn(self)
            }
            #[inline(always)]
            fn get_outofplace_scratch_len(&self) -> usize {
                $out_of_place_scratch_len_fn(self)
            }
            #[inline(always)]
            fn get_immutable_scratch_len(&self) -> usize {
                $immut_scratch_len(self)
            }
        }
        impl<T: FftNum> Length for $struct_name<T> {
            #[inline(always)]
            fn len(&self) -> usize {
                $len_fn(self)
            }
        }
        impl<T: FftNum> Direction for $struct_name<T> {
            #[inline(always)]
            fn fft_direction(&self) -> FftDirection {
                self.direction
            }
        }
    };
}

// FFT boilerplate macro that assumes the specified type is a newtype around a SIMD-agnostic kernel.
// Forwards basic calls to the inner type, and forwards main FFT calls to target feature functions
// Exactly the same as boilerplate_simd_fft, except this is parameterized on the scalar type,
// and the other is parameterized on the SIMD vector
macro_rules! boilerplate_scalar_fft {
    ($struct_name:ident, $(#[$attr:meta])*) => {
        impl<T: FftNum> $struct_name<T> {
            $(#[$attr])*
            fn process_with_target_feature(&self, buffer: &mut [Complex<T>], scratch: &mut [Complex<T>]) -> Result<(), crate::TransformError> {
                use crate::Length;
                crate::fft_helper::fft_helper_inplace(
                    buffer,
                    scratch,
                    self.len(),
                    self.get_inplace_scratch_len(),
                    |buffer, scratch| self.0.process_single(buffer, scratch),
                )
            }
            $(#[$attr])*
            fn process_immutable_with_target_feature(
                &self,
                input: &[Complex<T>],
                output: &mut [Complex<T>],
                scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                use crate::Length;
                crate::fft_helper::fft_helper_immut(
                    input,
                    output,
                    scratch,
                    self.len(),
                    self.get_immutable_scratch_len(),
                    |input, output, scratch|self.0.process_single_immutable(input, output, scratch),
                )
            }
            $(#[$attr])*
            fn process_outofplace_with_target_feature(
                &self,
                input: &mut [Complex<T>],
                output: &mut [Complex<T>],
                scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                use crate::Length;
                crate::fft_helper::fft_helper_outofplace(
                    input,
                    output,
                    scratch,
                    self.len(),
                    self.get_outofplace_scratch_len(),
                    |input, output, scratch| self.0.process_single_outofplace(input, output, scratch),
                )
            }
        }
        impl<T: FftNum> Fft<T> for $struct_name<T> {
            fn process_immutable_with_scratch(
                &self,
                input: &[Complex<T>],
                output: &mut [Complex<T>],
                scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                self.process_immutable_with_target_feature(input, output, scratch)
            }

            fn process_outofplace_with_scratch(
                &self,
                input: &mut [Complex<T>],
                output: &mut [Complex<T>],
                scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                self.process_outofplace_with_target_feature(input, output, scratch)
            }
            fn process_with_scratch(&self, buffer: &mut [Complex<T>], scratch: &mut [Complex<T>]) -> Result<(), crate::TransformError> {
                self.process_with_target_feature(buffer, scratch)
            }
            #[inline(always)]
            fn get_inplace_scratch_len(&self) -> usize {
                self.0.get_inplace_scratch_len()
            }
            #[inline(always)]
            fn get_outofplace_scratch_len(&self) -> usize {
                self.0.get_outofplace_scratch_len()
            }
            #[inline(always)]
            fn get_immutable_scratch_len(&self) -> usize {
                self.0.get_immutable_scratch_len()
            }
        }
        impl<T: FftNum> crate::Length for $struct_name<T> {
            #[inline(always)]
            fn len(&self) -> usize {
                self.0.len()
            }
        }
        impl<T: FftNum> crate::Direction for $struct_name<T> {
            #[inline(always)]
            fn fft_direction(&self) -> crate::FftDirection {
                self.0.fft_direction()
            }
        }
    };
}

// FFT boilerplate macro that assumes the specified type is a newtype around a SIMD-agnostic kernel.
// Forwards basic calls to the inner type, and forwards main FFT calls to target feature functions
#[cfg(any(
    all(target_arch = "x86_64", feature = "sse"),
    all(target_arch = "aarch64", any(feature = "neon", wavegraph_fcma)),
    all(target_arch = "wasm32", feature = "wasm_simd")
))]
macro_rules! boilerplate_simd_fft {
    ($struct_name:ident, $(#[$attr:meta])*) => {
        impl<V: SimdVector, T: FftNum> $struct_name<V, T> {
            $(#[$attr])*
            fn process_with_target_feature(&self, buffer: &mut [num_complex::Complex<T>], scratch: &mut [num_complex::Complex<T>]) -> Result<(), crate::TransformError> {
                use crate::Length;
                crate::fft_helper::fft_helper_inplace(
                    buffer,
                    scratch,
                    self.len(),
                    self.get_inplace_scratch_len(),
                    |buffer, scratch| self.0.process_single(buffer, scratch),
                )
            }
            $(#[$attr])*
            fn process_immutable_with_target_feature(
                &self,
                input: &[num_complex::Complex<T>],
                output: &mut [num_complex::Complex<T>],
                scratch: &mut [num_complex::Complex<T>],
            ) -> Result<(), crate::TransformError> {
                use crate::Length;
                crate::fft_helper::fft_helper_immut(
                    input,
                    output,
                    scratch,
                    self.len(),
                    self.get_immutable_scratch_len(),
                    |input, output, scratch|self.0.process_single_immutable(input, output, scratch),
                )
            }
            $(#[$attr])*
            fn process_outofplace_with_target_feature(
                &self,
                input: &mut [num_complex::Complex<T>],
                output: &mut [num_complex::Complex<T>],
                scratch: &mut [num_complex::Complex<T>],
            ) -> Result<(), crate::TransformError> {
                use crate::Length;
                crate::fft_helper::fft_helper_outofplace(
                    input,
                    output,
                    scratch,
                    self.len(),
                    self.get_outofplace_scratch_len(),
                    |input, output, scratch| self.0.process_single_outofplace(input, output, scratch),
                )
            }
        }
        impl<V: SimdVector, T: FftNum> Fft<T> for $struct_name<V, T> {
            fn process_immutable_with_scratch(
                &self,
                input: &[num_complex::Complex<T>],
                output: &mut [num_complex::Complex<T>],
                scratch: &mut [num_complex::Complex<T>],
            ) -> Result<(), crate::TransformError> {
                #[allow(unused_unsafe)]
                unsafe { self.process_immutable_with_target_feature(input, output, scratch) }
            }

            fn process_outofplace_with_scratch(
                &self,
                input: &mut [num_complex::Complex<T>],
                output: &mut [num_complex::Complex<T>],
                scratch: &mut [num_complex::Complex<T>],
            ) -> Result<(), crate::TransformError> {
                #[allow(unused_unsafe)]
                unsafe { self.process_outofplace_with_target_feature(input, output, scratch) }
            }
            fn process_with_scratch(&self, buffer: &mut [num_complex::Complex<T>], scratch: &mut [num_complex::Complex<T>]) -> Result<(), crate::TransformError> {
                #[allow(unused_unsafe)]
                unsafe { self.process_with_target_feature(buffer, scratch) }
            }
            #[inline(always)]
            fn get_inplace_scratch_len(&self) -> usize {
                self.0.get_inplace_scratch_len()
            }
            #[inline(always)]
            fn get_outofplace_scratch_len(&self) -> usize {
                self.0.get_outofplace_scratch_len()
            }
            #[inline(always)]
            fn get_immutable_scratch_len(&self) -> usize {
                self.0.get_immutable_scratch_len()
            }
        }
        impl<V: SimdVector, T: FftNum> crate::Length for $struct_name<V, T> {
            #[inline(always)]
            fn len(&self) -> usize {
                self.0.len()
            }
        }
        impl<V: SimdVector, T: FftNum> crate::Direction for $struct_name<V, T> {
            #[inline(always)]
            fn fft_direction(&self) -> crate::FftDirection {
                self.0.fft_direction()
            }
        }
    };
}

#[non_exhaustive]
#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum RadixFactor {
    Factor2,
    Factor3,
    Factor4,
    Factor5,
    Factor6,
    Factor7,
}
impl RadixFactor {
    pub const fn radix(&self) -> usize {
        // note: if we had rustc 1.66, we could just turn these values explicit discriminators on the enum
        match self {
            RadixFactor::Factor2 => 2,
            RadixFactor::Factor3 => 3,
            RadixFactor::Factor4 => 4,
            RadixFactor::Factor5 => 5,
            RadixFactor::Factor6 => 6,
            RadixFactor::Factor7 => 7,
        }
    }
}
