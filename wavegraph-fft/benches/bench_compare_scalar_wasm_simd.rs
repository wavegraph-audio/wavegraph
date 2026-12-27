//! Compare scalar and SIMD FFTs on the same WebAssembly runtime.
//!
//! Build the benchmark from the workspace root.
//!
//! ```sh
//! cargo build -p wavegraph-fft --release --target wasm32-wasip1 --features wasm_simd --bench bench_compare_scalar_wasm_simd
//! ```
//!
//! Run `target/wasm32-wasip1/release/deps/bench_compare_scalar_wasm_simd-*.wasm` with
//! `--bench` in a WASI runtime that supports SIMD. Give the runtime write
//! access to the working directory so Criterion can save the results.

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

// Make fft using WASM SIMD planner
fn bench_wasmsimd_32(b: &mut Bencher, len: usize) {
    let mut planner = wavegraph_fft::FftPlannerWasmSimd::new()
        .expect("WebAssembly SIMD was checked before registration");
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

// Make fft using WASM SIMD planner
fn bench_wasmsimd_64(b: &mut Bencher, len: usize) {
    let mut planner = wavegraph_fft::FftPlannerWasmSimd::new()
        .expect("WebAssembly SIMD was checked before registration");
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
    if wavegraph_fft::FftPlannerWasmSimd::<f32>::new().is_err() {
        eprintln!("Skipping benchmark, requires WebAssembly SIMD support");
        return;
    }

    const LENGTHS: &[usize] = &[
        4, 8, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536, 131072,
        262144, 524288, 1048576, 2097152, 4194304,
    ];

    for &len in LENGTHS {
        c.bench_function(&format!("wasmsimdcomparison_{len}_f32_scalar"), |b| {
            bench_scalar_32(b, len)
        });
        c.bench_function(&format!("wasmsimdcomparison_{len}_f64_scalar"), |b| {
            bench_scalar_64(b, len)
        });
        c.bench_function(&format!("wasmsimdcomparison_{len}_f32_wasmsimd"), |b| {
            bench_wasmsimd_32(b, len)
        });
        c.bench_function(&format!("wasmsimdcomparison_{len}_f64_wasmsimd"), |b| {
            bench_wasmsimd_64(b, len)
        });
    }
}

criterion_group! {
    name = benches;
    config = config::fast();
    targets = criterion_benchmark
}
criterion_main!(benches);
