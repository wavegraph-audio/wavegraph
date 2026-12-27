//! Check the hardware cosine transforms against the defining sums.

use super::{Config, Mock};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{
    Length,
    ac791n::{Dct23, Error, RealFft},
    num_complex::Complex32,
};

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn cosine_sums_and_round_trip() {
    // At N=30 the folded middle occupies one slot. The larger cases
    // exercise all three raw inverse gains (1, 5/4, and 15/8).
    let mut engine = Mock::default();
    for n in [30_u16, 128, 160, 240] {
        let fft = RealFft::new(usize::from(n), Config::real).expect("supported length");
        let poison = Complex32::new(f32::NAN, f32::NAN);
        let mut roots = vec![poison; fft.bins_len()];
        let plan = Dct23::new(fft, &mut roots).expect("one rotation per bin");
        assert_eq!(plan.len(), usize::from(n));
        assert_eq!(plan.get_scratch_len(), fft.bins_len());
        let mut work = vec![poison; plan.get_scratch_len()];

        // Use the same asymmetric input separately as samples and as
        // coefficients. This catches phase errors that cancel in a pair.
        let input: Vec<_> = (0..n)
            .map(|i| 0.23 * (0.31 * f32::from(i)).sin() + 0.57 * (0.41 * f32::from(i)).cos())
            .collect();
        let mut analysis = input.clone();
        let mut synthesis = input.clone();
        plan.dct2(&mut engine, &mut analysis, &mut work)
            .expect("DCT-II");
        work.fill(poison);
        plan.dct3(&mut engine, &mut synthesis, &mut work)
            .expect("DCT-III");

        // The transposed basis halves only the DC coefficient. Sum in
        // f64 and allow for fixed-point conversion and f32 rotations.
        let basis = |j: u16, k: u16| {
            (core::f64::consts::PI * (f64::from(j) + 0.5) * f64::from(k) / f64::from(n)).cos()
        };
        for k in 0..n {
            let mut ii = 0.0;
            let mut iii = 0.0;
            for (j, &x) in (0..n).zip(&input) {
                ii += f64::from(x) * basis(j, k);
                let weight = if j == 0 { 0.5 } else { 1.0 };
                iii += weight * f64::from(x) * basis(k, j);
            }
            assert!(
                (f64::from(analysis[usize::from(k)]) - ii).abs() < 5e-4,
                "II N={n} k={k}"
            );
            assert!(
                (f64::from(synthesis[usize::from(k)]) - iii).abs() < 5e-4,
                "III N={n} k={k}"
            );
        }

        // The cosine basis has squared norm N/2 after the DC weighting.
        plan.dct3(&mut engine, &mut analysis, &mut work)
            .expect("round trip");
        for (actual, expected) in analysis.iter().zip(input) {
            assert!(
                (actual * 2.0 / f32::from(n) - expected).abs() < 3e-5,
                "N={n}"
            );
        }
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn short_cosine_buffers_leave_samples_and_rotations_intact() {
    let fft = RealFft::new(30, Config::real).expect("supported length");
    let mut roots = [Complex32::default(); 16];
    assert_eq!(
        Dct23::new(fft, &mut roots[..15]).err(),
        Some(wavegraph_fft::TransformError::LengthMismatch)
    );
    assert_eq!(roots, [Complex32::default(); 16]);

    let plan = Dct23::new(fft, &mut roots).expect("16 bins");
    let mut engine = Mock::default();
    let mut input = [1.0; 30];
    let mut work = [Complex32::default(); 16];
    assert!(matches!(
        plan.dct2(&mut engine, &mut input, &mut work[..15]),
        Err(Error::InsufficientScratch)
    ));
    assert!(matches!(
        plan.dct3(&mut engine, &mut input[..29], &mut work),
        Err(Error::Length)
    ));
    assert_eq!(input, [1.0; 30]);
}
