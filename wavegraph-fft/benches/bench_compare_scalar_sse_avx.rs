//! Compare scalar, SSE, and AVX FFTs at the same lengths.

extern crate alloc;

use alloc::sync::Arc;
use wavegraph_fft::Fft;
use wavegraph_fft::num_complex::Complex;
use wavegraph_fft::num_traits::Zero;
mod config;

use criterion::{Bencher, Criterion, criterion_group, criterion_main};

// Make fft using scalar planner
fn bench_scalar_32(b: &mut Bencher, len: usize) {
    let mut planner = wavegraph_fft::FftPlannerScalar::new();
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

// Make fft using scalar planner
fn bench_scalar_64(b: &mut Bencher, len: usize) {
    let mut planner = wavegraph_fft::FftPlannerScalar::new();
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

// Make fft using sse planner
fn bench_sse_32(b: &mut Bencher, len: usize) {
    let mut planner =
        wavegraph_fft::FftPlannerSse::new().expect("SSE4.1 was checked before registration");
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

// Make fft using sse planner
fn bench_sse_64(b: &mut Bencher, len: usize) {
    let mut planner =
        wavegraph_fft::FftPlannerSse::new().expect("SSE4.1 was checked before registration");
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

// Make fft using sse planner
fn bench_avx_32(b: &mut Bencher, len: usize) {
    let mut planner =
        wavegraph_fft::FftPlannerAvx::new().expect("AVX was checked before registration");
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

// Make fft using sse planner
fn bench_avx_64(b: &mut Bencher, len: usize) {
    let mut planner =
        wavegraph_fft::FftPlannerAvx::new().expect("AVX was checked before registration");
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
    if wavegraph_fft::FftPlannerSse::<f32>::new().is_err()
        || wavegraph_fft::FftPlannerAvx::<f32>::new().is_err()
    {
        eprintln!("Skipping benchmark, requires SSE4.1 and AVX support");
        return;
    }

    const LENGTHS: &[usize] = &[
        16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536, 131072, 262144,
        524288, 1048576, 2097152, 4194304,
    ];

    for &len in LENGTHS {
        c.bench_function(&format!("comparison_{len}_f32_scalar"), |b| {
            bench_scalar_32(b, len)
        });
        c.bench_function(&format!("comparison_{len}_f64_scalar"), |b| {
            bench_scalar_64(b, len)
        });
        c.bench_function(&format!("comparison_{len}_f32_sse"), |b| {
            bench_sse_32(b, len)
        });
        c.bench_function(&format!("comparison_{len}_f64_sse"), |b| {
            bench_sse_64(b, len)
        });
        c.bench_function(&format!("comparison_{len}_f32_avx"), |b| {
            bench_avx_32(b, len)
        });
        c.bench_function(&format!("comparison_{len}_f64_avx"), |b| {
            bench_avx_64(b, len)
        });
    }
}

criterion_group! {
    name = benches;
    config = config::fast();
    targets = criterion_benchmark
}
criterion_main!(benches);
