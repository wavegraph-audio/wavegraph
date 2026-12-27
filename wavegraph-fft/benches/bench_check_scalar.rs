//! Check scalar FFT execution across a range of input lengths.

extern crate alloc;

use alloc::sync::Arc;
use wavegraph_fft::num_complex::Complex;
use wavegraph_fft::num_traits::Zero;
use wavegraph_fft::{Fft, FftDirection};
mod config;

use criterion::{Bencher, Criterion, criterion_group, criterion_main};

// Make fft using planner
fn bench_planned_32(b: &mut Bencher, len: usize) {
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

// Make fft using planner
fn bench_planned_64(b: &mut Bencher, len: usize) {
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

fn bench_radix3_32(b: &mut Bencher, len: usize) {
    let fft: Arc<dyn Fft<f32> + Send + Sync> = Arc::new(
        wavegraph_fft::algorithm::Radix3::new(len, FftDirection::Forward).expect("valid transform"),
    );

    let mut buffer: Vec<Complex<f32>> = vec![Complex::zero(); len];
    let mut scratch: Vec<Complex<f32>> = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}
fn bench_radix3_64(b: &mut Bencher, len: usize) {
    let fft: Arc<dyn Fft<f32> + Send + Sync> = Arc::new(
        wavegraph_fft::algorithm::Radix3::new(len, FftDirection::Forward).expect("valid transform"),
    );

    let mut buffer: Vec<Complex<f32>> = vec![Complex::zero(); len];
    let mut scratch: Vec<Complex<f32>> = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn criterion_benchmark(c: &mut Criterion) {
    for len in 2..200 {
        c.bench_function(&format!("bench_from2to1024_f32_{len}"), |b| {
            bench_planned_32(b, len)
        });
        c.bench_function(&format!("bench_from2to1024_f64_{len}"), |b| {
            bench_planned_64(b, len)
        });
    }

    const POWERS_OF_THREE: &[usize] = &[
        3, 9, 27, 81, 243, 729, 2187, 6561, 19683, 59049, 177147, 531441, 1594323, 4782969,
    ];
    for &len in POWERS_OF_THREE {
        c.bench_function(&format!("bench_power3_planned_scalar_f32_{len:07}"), |b| {
            bench_planned_32(b, len)
        });
        c.bench_function(&format!("bench_power3_planned_scalar_f64_{len:07}"), |b| {
            bench_planned_64(b, len)
        });
        c.bench_function(&format!("bench_power3_radix3_scalar_f32_{len:07}"), |b| {
            bench_radix3_32(b, len)
        });
        c.bench_function(&format!("bench_power3_radix3_scalar_f64_{len:07}"), |b| {
            bench_radix3_64(b, len)
        });
    }
}

criterion_group! {
    name = benches;
    config = config::fast();
    targets = criterion_benchmark
}
criterion_main!(benches);
