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
            imdct_with_scratch(&bins, &mut out, &mut work, &rotations, &roots)
                .expect("valid dimensions");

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

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn failed_fft_can_overwrite_scratch_before_retry() {
    use wavegraph_fft::mdct::try_imdct_with_fft;

    let bins = [1.0, 0.5, 0.0, 0.0, -0.125, 0.0, 0.0, -0.25];
    let mut rotations = [Complex32::default(); 4];
    let mut roots = [Complex32::default(); 2];
    fill_imdct_rotations(&mut rotations, 0.0625);
    fill_fft_roots(&mut roots);

    let mut work = [Complex32::default(); 4];
    let mut clean = [0.0; 16];
    imdct_with_scratch(&bins, &mut clean, &mut work, &rotations, &roots).expect("valid dimensions");

    // An unchanged NaN compares unequal, while signed zeros compare equal.
    let mut out = [f32::from_bits(0x7fc0_1234); 16];
    out[0] = -0.0;
    out[15] = 3.0;
    let saved = out.map(f32::to_bits);
    let result = try_imdct_with_fft(&bins, &mut out, &mut work, &rotations, |block| {
        assert_eq!(block.len(), 4);
        block.fill(Complex32::new(f32::NAN, f32::INFINITY));
        Err(17_u8)
    });
    assert_eq!(result, Err(wavegraph_fft::TransformError::Backend(17)));
    assert_eq!(out.map(f32::to_bits), saved);

    // Retry on the same storage, without reinitializing either buffer.
    imdct_with_scratch(&bins, &mut out, &mut work, &rotations, &roots).expect("valid dimensions");
    assert!(out.iter().all(|x| x.is_finite()));
    assert_eq!(out.map(f32::to_bits), clean.map(f32::to_bits));
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn validates_all_inverse_inputs_before_packing() {
    use wavegraph_fft::{TransformError, mdct::try_imdct_with_fft};
    let sentinel = Complex32::new(-1.0, 2.0);
    let mut scratch = [sentinel; 5];
    let mut output = [7.0; 17];
    for (n, samples, work, rotations, error) in [
        (0, 0, 0, 0, TransformError::InvalidLength),
        (6, 12, 3, 3, TransformError::InvalidLength),
        (8, 15, 4, 4, TransformError::LengthMismatch),
        (8, 17, 4, 4, TransformError::LengthMismatch),
        (8, 16, 3, 4, TransformError::InsufficientScratch),
        (8, 16, 5, 4, TransformError::LengthMismatch),
        (8, 16, 4, 3, TransformError::LengthMismatch),
        (8, 16, 4, 5, TransformError::LengthMismatch),
    ] {
        let mut called = false;
        let result = try_imdct_with_fft(
            &[1.0; 8][..n],
            &mut output[..samples],
            &mut scratch[..work],
            &[sentinel; 5][..rotations],
            |_| {
                called = true;
                Ok::<(), ()>(())
            },
        );
        assert_eq!(result, Err(error));
        assert!(!called);
    }
    for roots in [0, 1, 3] {
        let error = if roots == 1 {
            TransformError::LengthMismatch
        } else {
            TransformError::InvalidLength
        };
        assert_eq!(
            imdct_with_scratch(
                &[1.0; 8],
                &mut output[..16],
                &mut scratch[..4],
                &[sentinel; 4],
                &[sentinel; 3][..roots],
            ),
            Err(error)
        );
    }
    assert_eq!(output, [7.0; 17]);
    assert_eq!(scratch, [sentinel; 5]);
}
