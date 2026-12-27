{{arch.arch_include}}
use core::any::TypeId;
use alloc::sync::Arc;
use num_complex::Complex;

use crate::{common::FftNum, FftDirection};

use crate::array_utils::DoubleBuf;
use crate::twiddles;
use crate::{Direction, Fft, Length};

use crate::fft_helper::{
    fft_helper_immut, fft_helper_immut_unroll2x, fft_helper_inplace, fft_helper_inplace_unroll2x,
};

use crate::simd::simd_vector::SimdVector;
use crate::simd::simd_array::SimdComplexArrayMut;
use crate::simd::parallel_fft::ParallelFft;

use super::{{arch.name_snakecase}}_common::{assert_f32, assert_f64};
use super::{{arch.name_snakecase}}_utils::*;

#[allow(unused)]
use super::{{arch.name_snakecase}}_vector::*;
use super::{{arch.name_snakecase}}_butterflies::{ {{arch.name_camelcase}}F32ParallelButterfly2, {{arch.name_camelcase}}F64ParallelButterfly2};


// Generated {{arch.name_display}} butterflies for prime lengths. From wavegraph-fft, run
//     {{command_str}}
// Edit the generator or template in tools/gen_simd_butterflies and regenerate this file.
//
// Pairing DFT inputs x[n] and x[N - n] lets the two terms share a cosine.
// The sines have opposite signs, so one rotation of their difference supplies
// the imaginary term. This keeps the quadratic DFT small for short primes.

pub const fn prime_butterfly_lens() -> &'static [usize] {
    &[{{#each lengths }}{{this.len}}, {{/each}}]
}

/// Safety: The current machine must support the {{arch.target_feature_name}} target feature
#[target_feature(enable = "{{arch.target_feature_name}}")]
pub unsafe fn construct_prime_butterfly<T: FftNum>(len: usize, direction: FftDirection) -> Arc<dyn Fft<T> + Send + Sync> {
    let id_f32 = TypeId::of::<f32>();
    let id_f64 = TypeId::of::<f64>();
    let id_t = TypeId::of::<T>();
    if id_t == id_f32 {
        match len {
            {{#each lengths}}
            {{this.len}} => unsafe { Arc::new({{this.struct_name_32}}::new(direction)) },
            {{/each}}
            _ => unimplemented!("Invalid {{arch.name_display}} prime butterfly length: {len}"),
        }
    } else if id_t == id_f64 {
        match len {
            {{#each lengths}}
            {{this.len}} => unsafe { Arc::new({{this.struct_name_64}}::new(direction)) },
            {{/each}}
            _ => unimplemented!("Invalid {{arch.name_display}} prime butterfly length: {len}"),
        }
    } else {
        unimplemented!("Not f32 or f64");
    }
}

#[inline(always)]
fn make_twiddles<const TW: usize, T: FftNum>(len: usize, direction: FftDirection) -> [Complex<T>; TW] {
    // The constant term uses no twiddle. The other pairs use indices 1..=TW.
    core::array::from_fn(|i| twiddles::compute_twiddle(i.checked_add(1).expect("prime pair index fits usize"), len, direction))
}

{{#each lengths}}
pub struct {{this.parallel_struct_name_32}} {
    bf2: {{../arch.name_camelcase}}F32ParallelButterfly2,
    twiddles_re: [{{../arch.vector_f32}}; {{this.twiddle_len}}],
    twiddles_im: [{{../arch.vector_f32}}; {{this.twiddle_len}}],
}
impl {{this.parallel_struct_name_32}} {
    /// Safety: The current machine must support the {{../arch.target_feature_name}} instruction set
    #[target_feature(enable = "{{../arch.target_feature_name}}")]
    pub unsafe fn new(direction: FftDirection) -> Self {
        let twiddles = make_twiddles({{this.len}}, direction);
        Self {
            bf2: {{../arch.name_camelcase}}F32ParallelButterfly2::new(direction),
            twiddles_re: twiddles.map(|t| unsafe { SimdVector::broadcast_scalar(t.re) }),
            twiddles_im: twiddles.map(|t| unsafe { SimdVector::broadcast_scalar(t.im) }),
        }
    }
}
impl ParallelFft<{{../arch.vector_f32}}, {{this.len}}> for {{this.parallel_struct_name_32}} {
    #[inline(always)]
    fn parallel_fft(&self, data: [{{../arch.vector_f32}}; {{this.len}}]) -> [{{../arch.vector_f32}}; {{this.len}}] {
        {{#if ../arch.has_fused_rotate}}{{else}}let rotate = Rotate90F32::new(FftDirection::Inverse);

        {{/if}}
        // Safety: The current machine must support the {{../arch.target_feature_name}} instruction set. We specified this invariant in the constructor.
        unsafe {
{{this.impl_str}}
        }
    }
}

pub struct {{this.struct_name_32}}<T> {
    direction: FftDirection,
    parallel_fft: {{this.parallel_struct_name_32}},
    _phantom: core::marker::PhantomData<T>,
}

boilerplate_fft_{{../arch.name_snakecase}}_f32_butterfly!({{this.struct_name_32}}, {{this.len}}, |this: &{{this.struct_name_32}}<_>| this.direction);
impl<T: FftNum> {{this.struct_name_32}}<T> {
    /// Safety: The current machine must support the {{../arch.target_feature_name}} instruction set
    #[target_feature(enable = "{{../arch.target_feature_name}}")]
    pub unsafe fn new(direction: FftDirection) -> Self {
        assert_f32::<T>();
        Self {
            direction,
            parallel_fft: unsafe { {{this.parallel_struct_name_32}}::new(direction) },
            _phantom: core::marker::PhantomData,
        }
    }

    #[inline(always)]
    pub(crate) unsafe fn perform_fft_contiguous(&self, mut buffer: impl SimdComplexArrayMut<{{../arch.vector_f32}}>) {
        let values = unsafe { read_partial1_complex_to_array!(buffer, { {{ this.loadstore_indexes }} }) };

        let out = self.parallel_fft.parallel_fft(values);

        unsafe { write_partial_lo_complex_to_array!(out, buffer, { {{ this.loadstore_indexes }} } ); }
    }

    #[inline(always)]
    pub(crate) unsafe fn perform_parallel_fft_contiguous(&self, mut buffer: impl SimdComplexArrayMut<{{../arch.vector_f32}}>) {
        let input_packed = unsafe { read_complex_to_array!(buffer, { {{ this.loadstore_indexes_2x }} }) };

        let values = {{#if ../arch.swizzle_requires_unsafe}}unsafe {{/if}}{ [
{{ this.shuffle_in_str }}
        ] };

        let out = self.parallel_fft.parallel_fft(values);

        let out_packed = {{#if ../arch.swizzle_requires_unsafe}}unsafe {{/if}}{ [
{{ this.shuffle_out_str }}
        ] };

        unsafe { write_complex_to_array_strided!(out_packed, buffer, 2, { {{ this.loadstore_indexes }} }); }
    }
}

pub struct {{this.parallel_struct_name_64}} {
    bf2: {{../arch.name_camelcase}}F64ParallelButterfly2,
    twiddles_re: [{{../arch.vector_f64}}; {{this.twiddle_len}}],
    twiddles_im: [{{../arch.vector_f64}}; {{this.twiddle_len}}],
}
impl {{this.parallel_struct_name_64}} {
    /// Safety: The current machine must support the {{../arch.target_feature_name}} instruction set
    #[target_feature(enable = "{{../arch.target_feature_name}}")]
    pub unsafe fn new(direction: FftDirection) -> Self {
        let twiddles = make_twiddles({{this.len}}, direction);
        Self {
            bf2: {{../arch.name_camelcase}}F64ParallelButterfly2::new(direction),
            twiddles_re: twiddles.map(|t| unsafe { SimdVector::broadcast_scalar(t.re) }),
            twiddles_im: twiddles.map(|t| unsafe { SimdVector::broadcast_scalar(t.im) }),
        }
    }
}
impl ParallelFft<{{../arch.vector_f64}}, {{this.len}}> for {{this.parallel_struct_name_64}} {
    #[inline(always)]
    fn parallel_fft(&self, data: [{{../arch.vector_f64}}; {{this.len}}]) -> [{{../arch.vector_f64}}; {{this.len}}] {
        {{#if ../arch.has_fused_rotate}}{{else}}let rotate = Rotate90F64::new(FftDirection::Inverse);

        {{/if}}
        // Safety: The current machine must support the {{../arch.target_feature_name}} instruction set. We specified this invariant in the constructor.
        unsafe {
{{this.impl_str}}
        }
    }
}

pub struct {{this.struct_name_64}}<T> {
    direction: FftDirection,
    parallel_fft: {{this.parallel_struct_name_64}},
    _phantom: core::marker::PhantomData<T>,
}

boilerplate_fft_{{../arch.name_snakecase}}_f64_butterfly!({{this.struct_name_64}}, {{this.len}}, |this: &{{this.struct_name_64}}<_>| this.direction);
impl<T: FftNum> {{this.struct_name_64}}<T> {
    /// Safety: The current machine must support the {{../arch.target_feature_name}} instruction set
    #[target_feature(enable = "{{../arch.target_feature_name}}")]
    pub unsafe fn new(direction: FftDirection) -> Self {
        assert_f64::<T>();
        Self {
            direction,
            parallel_fft: unsafe { {{this.parallel_struct_name_64}}::new(direction) },
            _phantom: core::marker::PhantomData,
        }
    }

    #[inline(always)]
    pub(crate) unsafe fn perform_fft_contiguous(&self, mut buffer: impl SimdComplexArrayMut<{{../arch.vector_f64}}>) {
        let values = unsafe { read_complex_to_array!(buffer, { {{ this.loadstore_indexes }} }) };

        let out = self.parallel_fft.parallel_fft(values);

        unsafe { write_complex_to_array!(out, buffer, { {{ this.loadstore_indexes }} }); }
    }
}

{{/each}}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::test_utils::check_fft_algorithm;
    {{#each arch.extra_test_includes }}
    {{this}}
    {{/each}}

    macro_rules! test_butterfly_32_func {
        ($test_name:ident, $struct_name:ident, $size:expr) => {
            #[{{arch.test_attribute}}]
            fn $test_name() {
                {{#if arch.has_dynamic_cpu_features}}
                assert!({{arch.dynamic_cpu_feature_macro}}!("{{arch.cpu_feature_name}}"));
                {{/if}}

                let fwd = unsafe { $struct_name::new(FftDirection::Forward) };
                check_fft_algorithm::<f32>(&fwd, $size, FftDirection::Forward);

                let inv = unsafe { $struct_name::new(FftDirection::Inverse) };
                check_fft_algorithm::<f32>(&inv, $size, FftDirection::Inverse);
            }
        };
    }
    macro_rules! test_butterfly_64_func {
        ($test_name:ident, $struct_name:ident, $size:expr) => {
            #[{{arch.test_attribute}}]
            fn $test_name() {
                {{#if arch.has_dynamic_cpu_features}}
                assert!({{arch.dynamic_cpu_feature_macro}}!("{{arch.cpu_feature_name}}"));
                {{/if}}

                let fwd = unsafe { $struct_name::new(FftDirection::Forward) };
                check_fft_algorithm::<f64>(&fwd, $size, FftDirection::Forward);

                let inv = unsafe { $struct_name::new(FftDirection::Inverse) };
                check_fft_algorithm::<f64>(&inv, $size, FftDirection::Inverse);
            }
        };
    }
    {{#each lengths }}
    test_butterfly_32_func!(test_{{../arch.name_snakecase}}f32_butterfly{{this.len}}, {{this.struct_name_32}}, {{this.len}});
    {{/each}}
    {{#each lengths }}
    test_butterfly_64_func!(test_{{../arch.name_snakecase}}f64_butterfly{{this.len}}, {{this.struct_name_64}}, {{this.len}});
    {{/each}}
}
