//! Compare Neon and FCMA execution on AArch64.

extern crate alloc;

use alloc::sync::Arc;
use wavegraph_fft::Fft;
use wavegraph_fft::num_complex::Complex;
use wavegraph_fft::num_traits::Zero;
mod config;

use criterion::{Bencher, Criterion, criterion_group, criterion_main};

// Make fft using the Neon planner
fn bench_neon_32(b: &mut Bencher, len: usize) {
    let mut planner =
        wavegraph_fft::FftPlannerNeon::new().expect("Neon was checked before registration");
    let fft: Arc<dyn Fft<f32> + Send + Sync> = planner
        .plan_fft_forward(len)
        .expect("valid transform dimensions");

    let mut buffer: Vec<Complex<f32>> = vec![Complex::zero(); len];
    let mut scratch: Vec<Complex<f32>> = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

// Make fft using the Neon planner
fn bench_neon_64(b: &mut Bencher, len: usize) {
    let mut planner =
        wavegraph_fft::FftPlannerNeon::new().expect("Neon was checked before registration");
    let fft: Arc<dyn Fft<f64> + Send + Sync> = planner
        .plan_fft_forward(len)
        .expect("valid transform dimensions");

    let mut buffer: Vec<Complex<f64>> = vec![Complex::zero(); len];
    let mut scratch: Vec<Complex<f64>> = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

// Make fft using the FCMA planner
fn bench_fcma_32(b: &mut Bencher, len: usize) {
    let mut planner =
        wavegraph_fft::FftPlannerFcma::new().expect("FCMA was checked before registration");
    let fft: Arc<dyn Fft<f32> + Send + Sync> = planner
        .plan_fft_forward(len)
        .expect("valid transform dimensions");

    let mut buffer: Vec<Complex<f32>> = vec![Complex::zero(); len];
    let mut scratch: Vec<Complex<f32>> = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

// Make fft using the FCMA planner
fn bench_fcma_64(b: &mut Bencher, len: usize) {
    let mut planner =
        wavegraph_fft::FftPlannerFcma::new().expect("FCMA was checked before registration");
    let fft: Arc<dyn Fft<f64> + Send + Sync> = planner
        .plan_fft_forward(len)
        .expect("valid transform dimensions");

    let mut buffer: Vec<Complex<f64>> = vec![Complex::zero(); len];
    let mut scratch: Vec<Complex<f64>> = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn criterion_benchmark(c: &mut Criterion) {
    if wavegraph_fft::FftPlannerNeon::<f32>::new().is_err()
        || wavegraph_fft::FftPlannerFcma::<f32>::new().is_err()
    {
        eprintln!("Skipping benchmark, requires Neon and FCMA support");
        return;
    }

    // Powers of two, which go through radix4 and the hand written butterflies
    const POWERS_OF_TWO: &[usize] = &[
        4, 8, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536, 131072,
    ];

    // The prime butterfly lengths, some composites built from them, and larger primes that end up
    // in Rader's or Bluestein's with a prime butterfly somewhere inside
    const PRIME_LENGTHS: &[usize] = &[
        7, 11, 13, 17, 19, 23, 29, 31, 49, 121, 289, 961, 1000, 1009, 5000, 5003,
    ];

    // Lengths built from the small hand written butterflies other than the powers of two
    const OTHER_LENGTHS: &[usize] = &[
        3, 5, 6, 9, 10, 12, 15, 24, 27, 81, 243, 729, 2187, 6561, 1536, 12288,
    ];

    for &len in POWERS_OF_TWO
        .iter()
        .chain(PRIME_LENGTHS)
        .chain(OTHER_LENGTHS)
    {
        c.bench_function(&format!("fcmacomparison_{len}_f32_neon"), |b| {
            bench_neon_32(b, len)
        });
        c.bench_function(&format!("fcmacomparison_{len}_f32_fcma"), |b| {
            bench_fcma_32(b, len)
        });
        c.bench_function(&format!("fcmacomparison_{len}_f64_neon"), |b| {
            bench_neon_64(b, len)
        });
        c.bench_function(&format!("fcmacomparison_{len}_f64_fcma"), |b| {
            bench_fcma_64(b, len)
        });
    }
}

criterion_group! {
    name = benches;
    config = config::fast();
    targets = criterion_benchmark
}
criterion_main!(benches);
