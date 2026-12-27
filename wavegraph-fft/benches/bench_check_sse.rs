//! Check SSE FFT execution across a range of short input lengths.

extern crate alloc;

use alloc::sync::Arc;
use wavegraph_fft::Fft;
use wavegraph_fft::num_complex::Complex;
use wavegraph_fft::num_traits::Zero;
mod config;

use criterion::{Bencher, Criterion, criterion_group, criterion_main};

// Make fft using planner
fn bench_planned_32(b: &mut Bencher, len: usize) {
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

// Make fft using planner
fn bench_planned_64(b: &mut Bencher, len: usize) {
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

fn criterion_benchmark(c: &mut Criterion) {
    if wavegraph_fft::FftPlannerSse::<f32>::new().is_err() {
        eprintln!("Skipping benchmark, requires SSE4.1 support");
        return;
    }

    for len in 2..200 {
        c.bench_function(&format!("bench_from2to1024_f32_{len}"), |b| {
            bench_planned_32(b, len)
        });
        c.bench_function(&format!("bench_from2to1024_f64_{len}"), |b| {
            bench_planned_64(b, len)
        });
    }
}

criterion_group! {
    name = benches;
    config = config::fast();
    targets = criterion_benchmark
}
criterion_main!(benches);
