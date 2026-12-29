//! Fixed-size DFTs for odd primes N = 2H + 1. Scalar and SIMD kernels
//! share the half-circle of roots and the order of the sample pairs.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "N <= 31, H = N / 2, and pair indices are in 1..=H"
)]

use crate::{FftDirection, FftNum, array_utils::LoadStore, twiddles};
use num_complex::Complex;

/// For a forward transform, entry j - 1 is exp(-2 pi i j / N).
/// The inverse uses its conjugate. The omitted root at zero is one.
pub(crate) fn roots<T: FftNum, const N: usize, const H: usize>(
    direction: FftDirection,
) -> [Complex<T>; H] {
    const {
        assert!(H > 0 && H <= 15 && N == 2 * H + 1);
        // A composite length could give a zero residue for two nonzero
        // pair indices. The half-circle table excludes that entry.
        let mut divisor = 2;
        while divisor * divisor <= N {
            assert!(!N.is_multiple_of(divisor));
            divisor += 1;
        }
    }
    core::array::from_fn(|j| twiddles::compute_twiddle(j + 1, N, direction))
}

// With ordinary loops LLVM still computes residues at runtime for N = 29
// and 31. Expand both indices so the compiler can fold each lookup.
macro_rules! for_pairs {
    ($first:literal, $half:ident, |$j:ident| $body:block) => {
        for_pairs!(@expand $first, $half, $j, $body,
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15);
    };
    (@expand $first:literal, $half:ident, $j:ident, $body:block, $($index:literal),+) => {
        $(if $first <= $index && $index <= $half {
            const $j: usize = $index;
            $body
        })+
    };
}
#[cfg(any(
    wavegraph_sse,
    all(target_arch = "aarch64", feature = "neon"),
    wavegraph_fcma,
    all(target_arch = "wasm32", feature = "wasm_simd")
))]
pub(crate) use for_pairs;

/// Bin k weights sample j by root k*j modulo N. Reflecting the index
/// into 1..=H leaves cosine unchanged and negates sine.
#[inline(always)]
pub(crate) fn index<const N: usize>(k: usize, j: usize) -> (usize, bool) {
    let r = k * j % N;
    (r.min(N - r) - 1, r > N / 2)
}

/// Accumulate the contribution of the H sample pairs to bins K and N-K.
/// For a root c+i*s, the opposite sample has weight c-i*s. Their sum
/// contributes c*(a+b) + i*s*(a-b). The reflected bin flips the i term.
#[inline(always)]
fn bins<T: FftNum, const N: usize, const H: usize, const K: usize>(
    roots: &[Complex<T>; H],
    x0: Complex<T>,
    pairs: &[[Complex<T>; 2]; H],
) -> [Complex<T>; 2] {
    // Sample zero contributes to every bin. The first pair has root K
    // and initializes the sine sum without an extra addition of zero.
    let [sum, diff] = pairs[0];
    let w = roots[K - 1];
    let mut even = x0 + Complex::new(w.re * sum.re, w.re * sum.im);
    let mut odd = Complex::new(w.im * diff.re, w.im * diff.im);
    for_pairs!(2, H, |J| {
        let (i, reflect) = index::<N>(K, J);
        let w = roots[i];
        let s = if reflect { -w.im } else { w.im };
        let [sum, diff] = pairs[J - 1];
        even = even + Complex::new(w.re * sum.re, w.re * sum.im);
        odd = odd + Complex::new(s * diff.re, s * diff.im);
    });

    // Multiplication by i maps (re, im) to (-im, re).
    [
        Complex::new(even.re - odd.im, even.im + odd.re),
        Complex::new(even.re + odd.im, even.im - odd.re),
    ]
}

#[inline(always)]
pub(super) fn transform<T: FftNum, const N: usize, const H: usize>(
    roots: &[Complex<T>; H],
    mut buffer: impl LoadStore<T>,
) {
    // Read every pair before the first store so input and output can
    // alias. At DC every root is one, so only the sums contribute.
    let x0 = buffer.load(0);
    let mut dc = x0;
    let mut pairs = [[x0; 2]; H];
    for_pairs!(1, H, |J| {
        let a = buffer.load(J);
        let b = buffer.load(N - J);
        pairs[J - 1] = [a + b, a - b];
        dc = dc + pairs[J - 1][0];
    });

    let output = buffer
        .output()
        .first_chunk_mut::<N>()
        .expect("complete block");
    output[0] = dc;
    write_pairs(roots, x0, &pairs, output);
}

// The input is fully consumed. Both buffer layouts can now share the
// same unrolled kernel, including when input and output alias.
#[inline]
fn write_pairs<T: FftNum, const N: usize, const H: usize>(
    roots: &[Complex<T>; H],
    x0: Complex<T>,
    pairs: &[[Complex<T>; 2]; H],
    output: &mut [Complex<T>; N],
) {
    for_pairs!(1, H, |K| {
        [output[K], output[N - K]] = bins::<T, N, H, K>(roots, x0, pairs);
    });
}
