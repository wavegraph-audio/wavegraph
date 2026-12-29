//! Read and write whole complex samples independently of vector alignment.
//!
//! A 128-bit register contains two f32 samples or one f64 sample. Scalar
//! plans use the same algorithms with one sample per vector. Array indexing
//! checks the actual slice on each side of a separate-input transform.

use core::ops::{Deref, DerefMut};
use num_complex::Complex;
use num_traits::Zero;

use crate::{array_utils::DoubleBuf, simd::simd_vector::SimdVector};

pub trait SimdComplexArray<V: SimdVector>: Deref<Target = [Complex<V::ScalarType>]> {
    #[inline(always)]
    fn load(&self, index: usize) -> V {
        if V::COMPLEX_PER_VECTOR == 1 {
            self.load1_lo(index)
        } else {
            let &[lo, hi] = self[index..].first_chunk().expect("two complex samples");
            V::from_pair(lo, hi)
        }
    }

    #[inline(always)]
    fn load1_lo(&self, index: usize) -> V {
        V::from_pair(self[index], Complex::zero())
    }

    #[allow(dead_code)]
    #[inline(always)]
    fn load1_dup(&self, index: usize) -> V {
        let v = self[index];
        V::from_pair(v, v)
    }
}

impl<V: SimdVector> SimdComplexArray<V> for &[Complex<V::ScalarType>] {}
impl<V: SimdVector> SimdComplexArray<V> for &mut [Complex<V::ScalarType>] {}
impl<V: SimdVector> SimdComplexArray<V> for DoubleBuf<'_, V::ScalarType> {}

pub trait SimdComplexArrayMut<V: SimdVector>: SimdComplexArray<V> + DerefMut {
    #[inline(always)]
    fn store(&mut self, vector: V, index: usize) {
        if V::COMPLEX_PER_VECTOR == 1 {
            self.store1_lo(vector, index);
        } else {
            *self[index..]
                .first_chunk_mut()
                .expect("two complex samples") = vector.to_pair();
        }
    }

    #[inline(always)]
    fn store1_lo(&mut self, vector: V, index: usize) {
        self[index] = vector.to_pair()[0];
    }
}

impl<V: SimdVector> SimdComplexArrayMut<V> for &mut [Complex<V::ScalarType>] {}
impl<V: SimdVector> SimdComplexArrayMut<V> for DoubleBuf<'_, V::ScalarType> {}

#[cfg(all(
    test,
    any(
        wavegraph_sse,
        all(target_arch = "aarch64", feature = "neon"),
        wavegraph_fcma,
        all(target_arch = "wasm32", feature = "wasm_simd"),
    )
))]
pub(crate) fn check_lanes<F, D>(
    floats: impl Fn(F) -> [f32; 4],
    doubles: impl Fn([f64; 2]) -> D,
    unpack: impl Fn(D) -> [f64; 2],
) where
    F: SimdVector<ScalarType = f32>,
    D: SimdVector<ScalarType = f64>,
{
    // Place the first sample four bytes past a register boundary.
    #[repr(C, align(16))]
    struct Offset(f32, [Complex<f32>; 3]);
    let a = Complex::new(1.0, 2.0);
    let b = Complex::new(3.0, 4.0);
    let c = Complex::new(5.0, 6.0);
    let storage = Offset(0.0, [a, b, c]);
    let input = storage.1.as_slice();
    let pair: F = input.load(0);
    let last: F = input.load1_lo(2);
    assert_eq!(floats(pair), [1.0, 2.0, 3.0, 4.0]);
    assert_eq!(floats(last), [5.0, 6.0, 0.0, 0.0]);
    assert_eq!(floats(input.load1_dup(2)), [5.0, 6.0, 5.0, 6.0]);
    let mut output = Offset(0.0, [b; 3]);
    output.1.as_mut_slice().store(pair, 1);
    output.1.as_mut_slice().store1_lo(last, 0);
    assert_eq!(output.1, [c, a, b]);

    // Construct the double-precision register independently of load().
    let samples = [
        Complex::new(1.0, 2.0),
        Complex::new(3.0, 4.0),
        Complex::new(5.0, 6.0),
        Complex::new(7.0, 8.0),
    ];
    let mut output = [Complex::zero(); 4];
    for (index, &Complex { re, im }) in samples.iter().enumerate() {
        assert_eq!(unpack(samples.as_slice().load(index)), [re, im]);
        output.as_mut_slice().store(doubles([re, im]), index);
    }
    assert_eq!(output, samples);
}

#[cfg(all(test, wavegraph_sse))]
mod tests {
    use super::*;
    use core::arch::x86_64::__m128;

    // These operations copy register-sized values without doing arithmetic.
    // Even a two-sample input cannot authorize a two-sample output store.
    #[test]
    #[should_panic(expected = "two complex samples")]
    fn full_store_checks_the_output_slice() {
        let mut output = [Complex::zero()];
        let mut buffers = DoubleBuf {
            input: &[Complex::zero(); 2],
            output: &mut output,
        };
        buffers.store(__m128::zero_vector(), 0);
    }

    #[test]
    #[should_panic(expected = "two complex samples")]
    fn full_load_checks_the_input_slice() {
        let mut output = [Complex::zero(); 2];
        let buffers = DoubleBuf {
            input: &[Complex::zero()],
            output: &mut output,
        };
        let _: __m128 = buffers.load(0);
    }
}
