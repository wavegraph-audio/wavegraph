//! Unwindowed inverses overwrite the whole block before codec overlap.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{
    mdct::{fill_fft_roots, fill_imdct_rotations, imdct_with_scratch},
    num_complex::Complex32,
};

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The tested lengths are powers of two from 4 through 4096."
)]
fn short_and_long_blocks_share_a_root_grid() {
    // The largest Vorbis window has 4096 bins. Reuse its grid even
    // for the smallest transform to exercise every FFT stride.
    let mut roots = [Complex32::default(); 1024];
    fill_fft_roots(&mut roots);
    for size in [4_u16, 32, 64, 128, 256, 512, 1024, 2048, 4096] {
        let n = usize::from(size);
        let mut bins = vec![0.0; n];
        bins[0] = 1.0;
        bins[n - 1] = -0.25;
        let poison = Complex32::new(f32::NAN, f32::NAN);
        let mut rotations = vec![poison; n / 2];
        let mut work = vec![poison; n / 2];
        let mut out = vec![f32::NAN; 2 * n];

        // Vorbis uses unit gain. AAC uses 1/(2N). A negative gain
        // also exercises the extra quarter turn on each rotation.
        let count = f64::from(size);
        for gain in [1.0, 0.5 / count, -1.0] {
            fill_imdct_rotations(&mut rotations, gain);
            work.fill(poison);
            out.fill(f32::NAN);
            imdct_with_scratch(&bins, &mut out, &mut work, &rotations, &roots);

            // Only the two end bins contribute to the defining sum.
            for (t, &value) in (0..2 * size).zip(&out) {
                let shifted = f64::from(t) + 0.5 + 0.5 * count;
                let phase = core::f64::consts::PI / count * shifted;
                let expected = (0.5 * phase).cos() - 0.25 * ((count - 0.5) * phase).cos();
                let error = f64::from(value) / gain - expected;
                assert!(error.abs() < 2e-6, "N={n} t={t} gain={gain}");
            }
        }
    }
}
