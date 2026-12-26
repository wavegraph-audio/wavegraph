//! Check every column independently so a compensating inverse cannot
//! hide an incorrect sign, permutation, or DC factor.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::dct::fixed::{dct2_32, dct4_6, dct4_18};

fn check<const N: usize>(offset: f64, transform: fn(&[f32; N], &mut [f32; N])) {
    let n = u16::try_from(N).expect("small fixed transform");
    for j in 0..n {
        let mut input = [0.0; N];
        input[usize::from(j)] = 1.0;
        let mut actual = [f32::NAN; N];
        transform(&input, &mut actual);

        // Unit coefficient j isolates the cosine for that sample.
        // Only type IV shifts the frequency index by half a bin.
        let phase = core::f64::consts::PI * (f64::from(j) + 0.5) / f64::from(n);
        for (k, &sample) in (0..n).zip(&actual) {
            let expected = (phase * (f64::from(k) + offset)).cos();
            assert!(
                (f64::from(sample) - expected).abs() < 5e-6,
                "N={N} j={j} k={k}"
            );
        }
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn all_basis_vectors_match_cosine_definitions() {
    check(0.5, dct4_6);
    check(0.5, dct4_18);
    check(0.0, dct2_32);
}
