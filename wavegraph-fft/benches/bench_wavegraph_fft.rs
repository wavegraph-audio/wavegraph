//! Measure planning and execution across FFT algorithms and lengths.

extern crate alloc;

use alloc::sync::Arc;
mod config;

use criterion::{Bencher, Criterion, criterion_group, criterion_main};
use wavegraph_fft::algorithm::butterflies::*;
use wavegraph_fft::algorithm::*;
use wavegraph_fft::num_complex::Complex;
use wavegraph_fft::num_traits::Zero;
use wavegraph_fft::{Fft, FftDirection};

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length
fn bench_planned_f32(b: &mut Bencher, len: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let fft: Arc<dyn Fft<f32> + Send + Sync> = planner
        .plan_fft_forward(len)
        .expect("valid transform dimensions");
    assert_eq!(fft.len(), len);

    let mut buffer = vec![Complex::zero(); len];
    let mut scratch = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

// Powers of 4
fn planned32_p2_00000064(b: &mut Bencher) {
    bench_planned_f32(b, 64);
}
fn planned32_p2_00000128(b: &mut Bencher) {
    bench_planned_f32(b, 128);
}
fn planned32_p2_00000256(b: &mut Bencher) {
    bench_planned_f32(b, 256);
}
fn planned32_p2_00000512(b: &mut Bencher) {
    bench_planned_f32(b, 512);
}
fn planned32_p2_00001024(b: &mut Bencher) {
    bench_planned_f32(b, 1024);
}
fn planned32_p2_00002048(b: &mut Bencher) {
    bench_planned_f32(b, 2048);
}
fn planned32_p2_00004096(b: &mut Bencher) {
    bench_planned_f32(b, 4096);
}
fn planned32_p2_00016384(b: &mut Bencher) {
    bench_planned_f32(b, 16384);
}
fn planned32_p2_00065536(b: &mut Bencher) {
    bench_planned_f32(b, 65536);
}
fn planned32_p2_01048576(b: &mut Bencher) {
    bench_planned_f32(b, 1048576);
}
fn planned32_p2_16777216(b: &mut Bencher) {
    bench_planned_f32(b, 16777216);
}

// Powers of 5
fn planned32_p5_00125(b: &mut Bencher) {
    bench_planned_f32(b, 125);
}
fn planned32_p5_00625(b: &mut Bencher) {
    bench_planned_f32(b, 625);
}
fn planned32_p5_03125(b: &mut Bencher) {
    bench_planned_f32(b, 3125);
}
fn planned32_p5_15625(b: &mut Bencher) {
    bench_planned_f32(b, 15625);
}

// Powers of 7
fn planned32_p7_00343(b: &mut Bencher) {
    bench_planned_f32(b, 343);
}
fn planned32_p7_02401(b: &mut Bencher) {
    bench_planned_f32(b, 2401);
}
fn planned32_p7_16807(b: &mut Bencher) {
    bench_planned_f32(b, 16807);
}

// Prime lengths
// Prime lengths
fn planned32_prime_0005(b: &mut Bencher) {
    bench_planned_f32(b, 5);
}
fn planned32_prime_0017(b: &mut Bencher) {
    bench_planned_f32(b, 17);
}
fn planned32_prime_0149(b: &mut Bencher) {
    bench_planned_f32(b, 149);
}
fn planned32_prime_0151(b: &mut Bencher) {
    bench_planned_f32(b, 151);
}
fn planned32_prime_0251(b: &mut Bencher) {
    bench_planned_f32(b, 251);
}
fn planned32_prime_0257(b: &mut Bencher) {
    bench_planned_f32(b, 257);
}
fn planned32_prime_1009(b: &mut Bencher) {
    bench_planned_f32(b, 1009);
}
fn planned32_prime_1201(b: &mut Bencher) {
    bench_planned_f32(b, 1201);
}
fn planned32_prime_2017(b: &mut Bencher) {
    bench_planned_f32(b, 2017);
}
fn planned32_prime_2879(b: &mut Bencher) {
    bench_planned_f32(b, 2879);
}
fn planned32_prime_32767(b: &mut Bencher) {
    bench_planned_f32(b, 32767);
}
fn planned32_prime_65521(b: &mut Bencher) {
    bench_planned_f32(b, 65521);
}
fn planned32_prime_65537(b: &mut Bencher) {
    bench_planned_f32(b, 65537);
}
fn planned32_prime_746483(b: &mut Bencher) {
    bench_planned_f32(b, 746483);
}
fn planned32_prime_746497(b: &mut Bencher) {
    bench_planned_f32(b, 746497);
}

//primes raised to a power
fn planned32_primepower_044521(b: &mut Bencher) {
    bench_planned_f32(b, 44521);
} // 211^2
fn planned32_primepower_160801(b: &mut Bencher) {
    bench_planned_f32(b, 160801);
} // 401^2

// numbers times powers of two
fn planned32_composite_024576(b: &mut Bencher) {
    bench_planned_f32(b, 24576);
}
fn planned32_composite_020736(b: &mut Bencher) {
    bench_planned_f32(b, 20736);
}

// power of 2 times large prime
fn planned32_composite_032192(b: &mut Bencher) {
    bench_planned_f32(b, 32192);
}
fn planned32_composite_024028(b: &mut Bencher) {
    bench_planned_f32(b, 24028);
}

// small mixed composites times a large prime
fn planned32_composite_005472(b: &mut Bencher) {
    bench_planned_f32(b, 5472);
}
fn planned32_composite_030270(b: &mut Bencher) {
    bench_planned_f32(b, 30270);
}

// small mixed composites
fn planned32_composite_000018(b: &mut Bencher) {
    bench_planned_f32(b, 18);
}
fn planned32_composite_000360(b: &mut Bencher) {
    bench_planned_f32(b, 360);
}
fn planned32_composite_001200(b: &mut Bencher) {
    bench_planned_f32(b, 1200);
}
fn planned32_composite_044100(b: &mut Bencher) {
    bench_planned_f32(b, 44100);
}
fn planned32_composite_048000(b: &mut Bencher) {
    bench_planned_f32(b, 48000);
}
fn planned32_composite_046656(b: &mut Bencher) {
    bench_planned_f32(b, 46656);
}
fn planned32_composite_100000(b: &mut Bencher) {
    bench_planned_f32(b, 100000);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length
fn bench_planned_f64(b: &mut Bencher, len: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let fft: Arc<dyn Fft<f64> + Send + Sync> = planner
        .plan_fft_forward(len)
        .expect("valid transform dimensions");

    let mut buffer = vec![Complex::zero(); len];
    let mut scratch = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn planned64_p2_00000064(b: &mut Bencher) {
    bench_planned_f64(b, 64);
}
fn planned64_p2_00000128(b: &mut Bencher) {
    bench_planned_f64(b, 128);
}
fn planned64_p2_00000256(b: &mut Bencher) {
    bench_planned_f64(b, 256);
}
fn planned64_p2_00000512(b: &mut Bencher) {
    bench_planned_f64(b, 512);
}
fn planned64_p2_00001024(b: &mut Bencher) {
    bench_planned_f64(b, 1024);
}
fn planned64_p2_00002048(b: &mut Bencher) {
    bench_planned_f64(b, 2048);
}
fn planned64_p2_00004096(b: &mut Bencher) {
    bench_planned_f64(b, 4096);
}
fn planned64_p2_00016384(b: &mut Bencher) {
    bench_planned_f64(b, 16384);
}
fn planned64_p2_00065536(b: &mut Bencher) {
    bench_planned_f64(b, 65536);
}
fn planned64_p2_01048576(b: &mut Bencher) {
    bench_planned_f64(b, 1048576);
}
//#[bench] fn planned64_p2_16777216(b: &mut Bencher) { bench_planned_f64(b, 16777216); }

// Powers of 5
fn planned64_p5_00125(b: &mut Bencher) {
    bench_planned_f64(b, 125);
}
fn planned64_p5_00625(b: &mut Bencher) {
    bench_planned_f64(b, 625);
}
fn planned64_p5_03125(b: &mut Bencher) {
    bench_planned_f64(b, 3125);
}
fn planned64_p5_15625(b: &mut Bencher) {
    bench_planned_f64(b, 15625);
}

fn planned64_p7_00343(b: &mut Bencher) {
    bench_planned_f64(b, 343);
}
fn planned64_p7_02401(b: &mut Bencher) {
    bench_planned_f64(b, 2401);
}
fn planned64_p7_16807(b: &mut Bencher) {
    bench_planned_f64(b, 16807);
}

// Prime lengths
fn planned64_prime_0005(b: &mut Bencher) {
    bench_planned_f64(b, 5);
}
fn planned64_prime_0017(b: &mut Bencher) {
    bench_planned_f64(b, 17);
}
fn planned64_prime_0149(b: &mut Bencher) {
    bench_planned_f64(b, 149);
}
fn planned64_prime_0151(b: &mut Bencher) {
    bench_planned_f64(b, 151);
}
fn planned64_prime_0251(b: &mut Bencher) {
    bench_planned_f64(b, 251);
}
fn planned64_prime_0257(b: &mut Bencher) {
    bench_planned_f64(b, 257);
}
fn planned64_prime_1009(b: &mut Bencher) {
    bench_planned_f64(b, 1009);
}
fn planned64_prime_2017(b: &mut Bencher) {
    bench_planned_f64(b, 2017);
}
fn planned64_prime_2879(b: &mut Bencher) {
    bench_planned_f64(b, 2879);
}
fn planned64_prime_32767(b: &mut Bencher) {
    bench_planned_f64(b, 32767);
}
fn planned64_prime_65521(b: &mut Bencher) {
    bench_planned_f64(b, 65521);
}
fn planned64_prime_65537(b: &mut Bencher) {
    bench_planned_f64(b, 65537);
}
fn planned64_prime_746483(b: &mut Bencher) {
    bench_planned_f64(b, 746483);
}
fn planned64_prime_746497(b: &mut Bencher) {
    bench_planned_f64(b, 746497);
}

//primes raised to a power
fn planned64_primepower_044521(b: &mut Bencher) {
    bench_planned_f64(b, 44521);
} // 211^2
fn planned64_primepower_160801(b: &mut Bencher) {
    bench_planned_f64(b, 160801);
} // 401^2

// numbers times powers of two
fn planned64_composite_024576(b: &mut Bencher) {
    bench_planned_f64(b, 24576);
}
fn planned64_composite_020736(b: &mut Bencher) {
    bench_planned_f64(b, 20736);
}

// power of 2 times large prime
fn planned64_composite_032192(b: &mut Bencher) {
    bench_planned_f64(b, 32192);
}
fn planned64_composite_024028(b: &mut Bencher) {
    bench_planned_f64(b, 24028);
}

// small mixed composites times a large prime
fn planned64_composite_030270(b: &mut Bencher) {
    bench_planned_f64(b, 30270);
}

// small mixed composites
fn planned64_composite_000018(b: &mut Bencher) {
    bench_planned_f64(b, 18);
}
fn planned64_composite_000360(b: &mut Bencher) {
    bench_planned_f64(b, 360);
}
fn planned64_composite_044100(b: &mut Bencher) {
    bench_planned_f64(b, 44100);
}
fn planned64_composite_048000(b: &mut Bencher) {
    bench_planned_f64(b, 48000);
}
fn planned64_composite_046656(b: &mut Bencher) {
    bench_planned_f64(b, 46656);
}
fn planned64_composite_100000(b: &mut Bencher) {
    bench_planned_f64(b, 100000);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to the Good-Thomas algorithm
fn bench_good_thomas(b: &mut Bencher, width: usize, height: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let width_fft = planner
        .plan_fft_forward(width)
        .expect("valid transform dimensions");
    let height_fft = planner
        .plan_fft_forward(height)
        .expect("valid transform dimensions");

    let fft: Arc<dyn Fft<f32> + Send + Sync> =
        Arc::new(GoodThomasAlgorithm::new(width_fft, height_fft).expect("valid transform"));

    let mut buffer = vec![Complex::zero(); fft.len()];
    let mut scratch = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn good_thomas_0002_3(b: &mut Bencher) {
    bench_good_thomas(b, 2, 3);
}
fn good_thomas_0003_4(b: &mut Bencher) {
    bench_good_thomas(b, 3, 4);
}
fn good_thomas_0004_5(b: &mut Bencher) {
    bench_good_thomas(b, 4, 5);
}
fn good_thomas_0007_32(b: &mut Bencher) {
    bench_good_thomas(b, 7, 32);
}
fn good_thomas_0032_27(b: &mut Bencher) {
    bench_good_thomas(b, 32, 27);
}
fn good_thomas_0256_243(b: &mut Bencher) {
    bench_good_thomas(b, 256, 243);
}
fn good_thomas_2048_3(b: &mut Bencher) {
    bench_good_thomas(b, 2048, 3);
}
fn good_thomas_2048_2187(b: &mut Bencher) {
    bench_good_thomas(b, 2048, 2187);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to the Good-Thomas algorithm
fn bench_good_thomas_f64(b: &mut Bencher, width: usize, height: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let width_fft = planner
        .plan_fft_forward(width)
        .expect("valid transform dimensions");
    let height_fft = planner
        .plan_fft_forward(height)
        .expect("valid transform dimensions");

    let fft: Arc<dyn Fft<f64> + Send + Sync> =
        Arc::new(GoodThomasAlgorithm::new(width_fft, height_fft).expect("valid transform"));

    let mut buffer = vec![Complex::zero(); fft.len()];
    let mut scratch = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn good_thomas_64_0002_3(b: &mut Bencher) {
    bench_good_thomas_f64(b, 2, 3);
}
fn good_thomas_64_0003_4(b: &mut Bencher) {
    bench_good_thomas_f64(b, 3, 4);
}
fn good_thomas_64_0004_5(b: &mut Bencher) {
    bench_good_thomas_f64(b, 4, 5);
}
fn good_thomas_64_0007_32(b: &mut Bencher) {
    bench_good_thomas_f64(b, 7, 32);
}
fn good_thomas_64_0032_27(b: &mut Bencher) {
    bench_good_thomas_f64(b, 32, 27);
}
fn good_thomas_64_0256_243(b: &mut Bencher) {
    bench_good_thomas_f64(b, 256, 243);
}
fn good_thomas_64_2048_3(b: &mut Bencher) {
    bench_good_thomas_f64(b, 2048, 3);
}
fn good_thomas_64_2048_2187(b: &mut Bencher) {
    bench_good_thomas_f64(b, 2048, 2187);
}

/// Times just the FFT setup (not execution)
/// for a given length, specific to the Good-Thomas algorithm
fn bench_good_thomas_setup(b: &mut Bencher, width: usize, height: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let width_fft = planner
        .plan_fft_forward(width)
        .expect("valid transform dimensions");
    let height_fft = planner
        .plan_fft_forward(height)
        .expect("valid transform dimensions");

    b.iter(|| {
        let fft: Arc<dyn Fft<f32> + Send + Sync> = Arc::new(
            GoodThomasAlgorithm::new(Arc::clone(&width_fft), Arc::clone(&height_fft))
                .expect("valid transform"),
        );
        core::hint::black_box(fft);
    });
}

fn good_thomas_setup_0002_3(b: &mut Bencher) {
    bench_good_thomas_setup(b, 2, 3);
}
fn good_thomas_setup_0003_4(b: &mut Bencher) {
    bench_good_thomas_setup(b, 3, 4);
}
fn good_thomas_setup_0004_5(b: &mut Bencher) {
    bench_good_thomas_setup(b, 4, 5);
}
fn good_thomas_setup_0007_32(b: &mut Bencher) {
    bench_good_thomas_setup(b, 7, 32);
}
fn good_thomas_setup_0032_27(b: &mut Bencher) {
    bench_good_thomas_setup(b, 32, 27);
}
fn good_thomas_setup_0256_243(b: &mut Bencher) {
    bench_good_thomas_setup(b, 256, 243);
}
fn good_thomas_setup_2048_3(b: &mut Bencher) {
    bench_good_thomas_setup(b, 2048, 3);
}
fn good_thomas_setup_2048_2187(b: &mut Bencher) {
    bench_good_thomas_setup(b, 2048, 2187);
}

/// Times just the FFT setup (not execution)
/// for a given length, specific to MixedRadix
fn bench_mixed_radix_setup(b: &mut Bencher, width: usize, height: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let width_fft = planner
        .plan_fft_forward(width)
        .expect("valid transform dimensions");
    let height_fft = planner
        .plan_fft_forward(height)
        .expect("valid transform dimensions");

    b.iter(|| {
        let fft: Arc<dyn Fft<f32> + Send + Sync> = Arc::new(
            MixedRadix::new(Arc::clone(&width_fft), Arc::clone(&height_fft))
                .expect("valid transform"),
        );
        core::hint::black_box(fft);
    });
}

fn setup_mixed_radix_0002_3(b: &mut Bencher) {
    bench_mixed_radix_setup(b, 2, 3);
}
fn setup_mixed_radix_0003_4(b: &mut Bencher) {
    bench_mixed_radix_setup(b, 3, 4);
}
fn setup_mixed_radix_0004_5(b: &mut Bencher) {
    bench_mixed_radix_setup(b, 4, 5);
}
fn setup_mixed_radix_0007_32(b: &mut Bencher) {
    bench_mixed_radix_setup(b, 7, 32);
}
fn setup_mixed_radix_0032_27(b: &mut Bencher) {
    bench_mixed_radix_setup(b, 32, 27);
}
fn setup_mixed_radix_0256_243(b: &mut Bencher) {
    bench_mixed_radix_setup(b, 256, 243);
}
fn setup_mixed_radix_2048_3(b: &mut Bencher) {
    bench_mixed_radix_setup(b, 2048, 3);
}
fn setup_mixed_radix_2048_2187(b: &mut Bencher) {
    bench_mixed_radix_setup(b, 2048, 2187);
}

/// Times just the FFT setup (not execution)
/// for a given length, specific to MixedRadix
fn bench_small_mixed_radix_setup(b: &mut Bencher, width: usize, height: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let width_fft = planner
        .plan_fft_forward(width)
        .expect("valid transform dimensions");
    let height_fft = planner
        .plan_fft_forward(height)
        .expect("valid transform dimensions");

    b.iter(|| {
        let fft: Arc<dyn Fft<f32> + Send + Sync> = Arc::new(
            MixedRadixSmall::new(Arc::clone(&width_fft), Arc::clone(&height_fft))
                .expect("valid transform"),
        );
        core::hint::black_box(fft);
    });
}

fn setup_small_mixed_radix_0002_3(b: &mut Bencher) {
    bench_small_mixed_radix_setup(b, 2, 3);
}
fn setup_small_mixed_radix_0003_4(b: &mut Bencher) {
    bench_small_mixed_radix_setup(b, 3, 4);
}
fn setup_small_mixed_radix_0004_5(b: &mut Bencher) {
    bench_small_mixed_radix_setup(b, 4, 5);
}
fn setup_small_mixed_radix_0007_32(b: &mut Bencher) {
    bench_small_mixed_radix_setup(b, 7, 32);
}
fn setup_small_mixed_radix_0032_27(b: &mut Bencher) {
    bench_small_mixed_radix_setup(b, 32, 27);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to the Mixed-Radix algorithm
fn bench_mixed_radix(b: &mut Bencher, width: usize, height: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let width_fft = planner
        .plan_fft_forward(width)
        .expect("valid transform dimensions");
    let height_fft = planner
        .plan_fft_forward(height)
        .expect("valid transform dimensions");

    let fft: Arc<dyn Fft<_> + Send + Sync> =
        Arc::new(MixedRadix::new(width_fft, height_fft).expect("valid transform"));

    let mut buffer = vec![
        Complex {
            re: 0_f32,
            im: 0_f32
        };
        fft.len()
    ];
    let mut scratch = vec![
        Complex {
            re: 0_f32,
            im: 0_f32
        };
        fft.get_inplace_scratch_len()
    ];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn mixed_radix_0002_3(b: &mut Bencher) {
    bench_mixed_radix(b, 2, 3);
}
fn mixed_radix_0003_4(b: &mut Bencher) {
    bench_mixed_radix(b, 3, 4);
}
fn mixed_radix_0004_5(b: &mut Bencher) {
    bench_mixed_radix(b, 4, 5);
}
fn mixed_radix_0007_32(b: &mut Bencher) {
    bench_mixed_radix(b, 7, 32);
}
fn mixed_radix_0032_27(b: &mut Bencher) {
    bench_mixed_radix(b, 32, 27);
}
fn mixed_radix_0256_243(b: &mut Bencher) {
    bench_mixed_radix(b, 256, 243);
}
fn mixed_radix_2048_3(b: &mut Bencher) {
    bench_mixed_radix(b, 2048, 3);
}
fn mixed_radix_2048_2187(b: &mut Bencher) {
    bench_mixed_radix(b, 2048, 2187);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to the Mixed-Radix algorithm
fn bench_mixed_radix_f64(b: &mut Bencher, width: usize, height: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let width_fft = planner
        .plan_fft_forward(width)
        .expect("valid transform dimensions");
    let height_fft = planner
        .plan_fft_forward(height)
        .expect("valid transform dimensions");

    let fft: Arc<dyn Fft<_> + Send + Sync> =
        Arc::new(MixedRadix::new(width_fft, height_fft).expect("valid transform"));

    let mut buffer = vec![
        Complex {
            re: 0_f64,
            im: 0_f64
        };
        fft.len()
    ];
    let mut scratch = vec![
        Complex {
            re: 0_f64,
            im: 0_f64
        };
        fft.get_inplace_scratch_len()
    ];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn mixed_radix_64_0002_3(b: &mut Bencher) {
    bench_mixed_radix_f64(b, 2, 3);
}
fn mixed_radix_64_0003_4(b: &mut Bencher) {
    bench_mixed_radix_f64(b, 3, 4);
}
fn mixed_radix_64_0004_5(b: &mut Bencher) {
    bench_mixed_radix_f64(b, 4, 5);
}
fn mixed_radix_64_0007_32(b: &mut Bencher) {
    bench_mixed_radix_f64(b, 7, 32);
}
fn mixed_radix_64_0032_27(b: &mut Bencher) {
    bench_mixed_radix_f64(b, 32, 27);
}
fn mixed_radix_64_0256_243(b: &mut Bencher) {
    bench_mixed_radix_f64(b, 256, 243);
}
fn mixed_radix_64_2048_3(b: &mut Bencher) {
    bench_mixed_radix_f64(b, 2048, 3);
}
fn mixed_radix_64_2048_2187(b: &mut Bencher) {
    bench_mixed_radix_f64(b, 2048, 2187);
}

fn plan_butterfly_fft(len: usize) -> Arc<dyn Fft<f32> + Send + Sync> {
    match len {
        2 => Arc::new(Butterfly2::new(FftDirection::Forward)),
        3 => Arc::new(Butterfly3::new(FftDirection::Forward)),
        4 => Arc::new(Butterfly4::new(FftDirection::Forward)),
        5 => Arc::new(Butterfly5::new(FftDirection::Forward)),
        6 => Arc::new(Butterfly6::new(FftDirection::Forward)),
        7 => Arc::new(Butterfly7::new(FftDirection::Forward)),
        8 => Arc::new(Butterfly8::new(FftDirection::Forward)),
        16 => Arc::new(Butterfly16::new(FftDirection::Forward)),
        32 => Arc::new(Butterfly32::new(FftDirection::Forward)),
        _ => unreachable!("unsupported benchmark butterfly size {len}"),
    }
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to the MixedRadixSmall algorithm
fn bench_mixed_radix_small(b: &mut Bencher, width: usize, height: usize) {
    let width_fft = plan_butterfly_fft(width);
    let height_fft = plan_butterfly_fft(height);

    let fft: Arc<dyn Fft<_> + Send + Sync> =
        Arc::new(MixedRadixSmall::new(width_fft, height_fft).expect("valid transform"));

    let mut signal = vec![
        Complex {
            re: 0_f32,
            im: 0_f32
        };
        fft.len()
    ];
    let mut spectrum = signal.clone();
    b.iter(|| {
        fft.process_with_scratch(&mut signal, &mut spectrum)
            .expect("valid transform dimensions");
    });
}

fn mixed_radix_small_0002_3(b: &mut Bencher) {
    bench_mixed_radix_small(b, 2, 3);
}
fn mixed_radix_small_0003_4(b: &mut Bencher) {
    bench_mixed_radix_small(b, 3, 4);
}
fn mixed_radix_small_0004_5(b: &mut Bencher) {
    bench_mixed_radix_small(b, 4, 5);
}
fn mixed_radix_small_0007_32(b: &mut Bencher) {
    bench_mixed_radix_small(b, 7, 32);
}

fn plan_butterfly_fft_f64(len: usize) -> Arc<dyn Fft<f64> + Send + Sync> {
    match len {
        2 => Arc::new(Butterfly2::new(FftDirection::Forward)),
        3 => Arc::new(Butterfly3::new(FftDirection::Forward)),
        4 => Arc::new(Butterfly4::new(FftDirection::Forward)),
        5 => Arc::new(Butterfly5::new(FftDirection::Forward)),
        6 => Arc::new(Butterfly6::new(FftDirection::Forward)),
        7 => Arc::new(Butterfly7::new(FftDirection::Forward)),
        8 => Arc::new(Butterfly8::new(FftDirection::Forward)),
        16 => Arc::new(Butterfly16::new(FftDirection::Forward)),
        32 => Arc::new(Butterfly32::new(FftDirection::Forward)),
        _ => unreachable!("unsupported benchmark butterfly size {len}"),
    }
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to the MixedRadixSmall algorithm
fn bench_mixed_radix_small_f64(b: &mut Bencher, width: usize, height: usize) {
    let width_fft = plan_butterfly_fft_f64(width);
    let height_fft = plan_butterfly_fft_f64(height);

    let fft: Arc<dyn Fft<_> + Send + Sync> =
        Arc::new(MixedRadixSmall::new(width_fft, height_fft).expect("valid transform"));

    let mut signal = vec![
        Complex {
            re: 0_f64,
            im: 0_f64
        };
        fft.len()
    ];
    let mut spectrum = signal.clone();
    b.iter(|| {
        fft.process_with_scratch(&mut signal, &mut spectrum)
            .expect("valid transform dimensions");
    });
}

fn mixed_radix_small_64_0002_3(b: &mut Bencher) {
    bench_mixed_radix_small_f64(b, 2, 3);
}
fn mixed_radix_small_64_0003_4(b: &mut Bencher) {
    bench_mixed_radix_small_f64(b, 3, 4);
}
fn mixed_radix_small_64_0004_5(b: &mut Bencher) {
    bench_mixed_radix_small_f64(b, 4, 5);
}
fn mixed_radix_small_64_0007_32(b: &mut Bencher) {
    bench_mixed_radix_small_f64(b, 7, 32);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to the Mixed-Radix Double Butterfly algorithm
fn bench_good_thomas_small(b: &mut Bencher, width: usize, height: usize) {
    let width_fft = plan_butterfly_fft(width);
    let height_fft = plan_butterfly_fft(height);

    let fft: Arc<dyn Fft<_> + Send + Sync> =
        Arc::new(GoodThomasAlgorithmSmall::new(width_fft, height_fft).expect("valid transform"));

    let mut signal = vec![
        Complex {
            re: 0_f32,
            im: 0_f32
        };
        fft.len()
    ];
    let mut spectrum = signal.clone();
    b.iter(|| {
        fft.process_with_scratch(&mut signal, &mut spectrum)
            .expect("valid transform dimensions");
    });
}

fn good_thomas_small_0002_3(b: &mut Bencher) {
    bench_good_thomas_small(b, 2, 3);
}
fn good_thomas_small_0003_4(b: &mut Bencher) {
    bench_good_thomas_small(b, 3, 4);
}
fn good_thomas_small_0004_5(b: &mut Bencher) {
    bench_good_thomas_small(b, 4, 5);
}
fn good_thomas_small_0007_32(b: &mut Bencher) {
    bench_good_thomas_small(b, 7, 32);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to the Mixed-Radix Double Butterfly algorithm
fn bench_good_thomas_small_f64(b: &mut Bencher, width: usize, height: usize) {
    let width_fft = plan_butterfly_fft_f64(width);
    let height_fft = plan_butterfly_fft_f64(height);

    let fft: Arc<dyn Fft<_> + Send + Sync> =
        Arc::new(GoodThomasAlgorithmSmall::new(width_fft, height_fft).expect("valid transform"));

    let mut signal = vec![
        Complex {
            re: 0_f64,
            im: 0_f64
        };
        fft.len()
    ];
    let mut spectrum = signal.clone();
    b.iter(|| {
        fft.process_with_scratch(&mut signal, &mut spectrum)
            .expect("valid transform dimensions");
    });
}

fn good_thomas_small_64_0002_3(b: &mut Bencher) {
    bench_good_thomas_small_f64(b, 2, 3);
}
fn good_thomas_small_64_0003_4(b: &mut Bencher) {
    bench_good_thomas_small_f64(b, 3, 4);
}
fn good_thomas_small_64_0004_5(b: &mut Bencher) {
    bench_good_thomas_small_f64(b, 4, 5);
}
fn good_thomas_small_64_0007_32(b: &mut Bencher) {
    bench_good_thomas_small_f64(b, 7, 32);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to Rader's algorithm
fn bench_raders_scalar(b: &mut Bencher, len: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let inner_fft = planner
        .plan_fft_forward(
            len.checked_sub(1)
                .expect("Rader's algorithm requires a prime length"),
        )
        .expect("valid transform");

    let fft: Arc<dyn Fft<_> + Send + Sync> =
        Arc::new(RadersAlgorithm::new(inner_fft).expect("valid transform"));

    let mut buffer = vec![
        Complex {
            re: 0_f32,
            im: 0_f32
        };
        len
    ];
    let mut scratch = vec![
        Complex {
            re: 0_f32,
            im: 0_f32
        };
        fft.get_inplace_scratch_len()
    ];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn raders_fft_scalar_prime_0005(b: &mut Bencher) {
    bench_raders_scalar(b, 5);
}
fn raders_fft_scalar_prime_0017(b: &mut Bencher) {
    bench_raders_scalar(b, 17);
}
fn raders_fft_scalar_prime_0149(b: &mut Bencher) {
    bench_raders_scalar(b, 149);
}
fn raders_fft_scalar_prime_0151(b: &mut Bencher) {
    bench_raders_scalar(b, 151);
}
fn raders_fft_scalar_prime_0251(b: &mut Bencher) {
    bench_raders_scalar(b, 251);
}
fn raders_fft_scalar_prime_0257(b: &mut Bencher) {
    bench_raders_scalar(b, 257);
}
fn raders_fft_scalar_prime_1009(b: &mut Bencher) {
    bench_raders_scalar(b, 1009);
}
fn raders_fft_scalar_prime_2017(b: &mut Bencher) {
    bench_raders_scalar(b, 2017);
}
fn raders_fft_scalar_prime_12289(b: &mut Bencher) {
    bench_raders_scalar(b, 12289);
}
fn raders_fft_scalar_prime_18433(b: &mut Bencher) {
    bench_raders_scalar(b, 18433);
}
fn raders_fft_scalar_prime_65521(b: &mut Bencher) {
    bench_raders_scalar(b, 65521);
}
fn raders_fft_scalar_prime_65537(b: &mut Bencher) {
    bench_raders_scalar(b, 65537);
}
fn raders_fft_scalar_prime_746483(b: &mut Bencher) {
    bench_raders_scalar(b, 746483);
}
fn raders_fft_scalar_prime_746497(b: &mut Bencher) {
    bench_raders_scalar(b, 746497);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to Bluestein's Algorithm
fn bench_bluesteins_scalar_prime(b: &mut Bencher, len: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let inner_fft = planner
        .plan_fft_forward(
            len.checked_mul(2)
                .and_then(|twice| twice.checked_sub(1))
                .and_then(usize::checked_next_power_of_two)
                .expect("the benchmark convolution length fits in usize"),
        )
        .expect("valid transform");
    let fft: Arc<dyn Fft<f32> + Send + Sync> =
        Arc::new(BluesteinsAlgorithm::new(len, inner_fft).expect("valid transform"));

    let mut buffer = vec![Zero::zero(); len];
    let mut scratch = vec![Zero::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn bench_bluesteins_scalar_prime_0005(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 5);
}
fn bench_bluesteins_scalar_prime_0017(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 17);
}
fn bench_bluesteins_scalar_prime_0149(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 149);
}
fn bench_bluesteins_scalar_prime_0151(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 151);
}
fn bench_bluesteins_scalar_prime_0251(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 251);
}
fn bench_bluesteins_scalar_prime_0257(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 257);
}
fn bench_bluesteins_scalar_prime_1009(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 1009);
}
fn bench_bluesteins_scalar_prime_2017(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 2017);
}
fn bench_bluesteins_scalar_prime_32767(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 32767);
}
fn bench_bluesteins_scalar_prime_65521(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 65521);
}
fn bench_bluesteins_scalar_prime_65537(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 65537);
}
fn bench_bluesteins_scalar_prime_746483(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 746483);
}
fn bench_bluesteins_scalar_prime_746497(b: &mut Bencher) {
    bench_bluesteins_scalar_prime(b, 746497);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to Rader's algorithm
fn bench_radix4(b: &mut Bencher, len: usize) {
    assert!(len.is_multiple_of(4));

    let fft = Radix4::new(len, FftDirection::Forward).expect("valid transform");

    let mut signal = vec![
        Complex {
            re: 0_f32,
            im: 0_f32
        };
        len
    ];
    let mut spectrum = signal.clone();
    b.iter(|| {
        fft.process_outofplace_with_scratch(&mut signal, &mut spectrum, &mut [])
            .expect("valid transform dimensions");
    });
}

fn radix4_64(b: &mut Bencher) {
    bench_radix4(b, 64);
}
fn radix4_256(b: &mut Bencher) {
    bench_radix4(b, 256);
}
fn radix4_1024(b: &mut Bencher) {
    bench_radix4(b, 1024);
}
fn radix4_65536(b: &mut Bencher) {
    bench_radix4(b, 65536);
}
fn radix4_1048576(b: &mut Bencher) {
    bench_radix4(b, 1048576);
}
//#[bench] fn radix4_16777216(b: &mut Bencher) { bench_radix4(b, 16777216); }

fn get_mixed_radix_power2(len: usize) -> Arc<dyn Fft<f32> + Send + Sync> {
    match len {
        8 => Arc::new(Butterfly8::new(FftDirection::Forward)),
        16 => Arc::new(Butterfly16::new(FftDirection::Forward)),
        32 => Arc::new(Butterfly32::new(FftDirection::Forward)),
        _ => {
            let zeroes = len.trailing_zeros();
            assert!(zeroes.is_multiple_of(2));
            let half_zeroes = zeroes / 2;
            let inner = get_mixed_radix_power2(1 << half_zeroes);
            Arc::new(MixedRadix::new(Arc::clone(&inner), inner).expect("valid transform"))
        }
    }
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to Rader's algorithm
fn bench_mixed_radix_power2(b: &mut Bencher, len: usize) {
    let fft = get_mixed_radix_power2(len);

    let mut buffer = vec![Zero::zero(); len];
    let mut scratch = vec![Zero::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn mixed_radix_power2_00000256(b: &mut Bencher) {
    bench_mixed_radix_power2(b, 256);
}
fn mixed_radix_power2_00001024(b: &mut Bencher) {
    bench_mixed_radix_power2(b, 1024);
}
fn mixed_radix_power2_00004096(b: &mut Bencher) {
    bench_mixed_radix_power2(b, 4096);
}
fn mixed_radix_power2_00065536(b: &mut Bencher) {
    bench_mixed_radix_power2(b, 65536);
}
fn mixed_radix_power2_01048576(b: &mut Bencher) {
    bench_mixed_radix_power2(b, 1048576);
}
fn mixed_radix_power2_16777216(b: &mut Bencher) {
    bench_mixed_radix_power2(b, 16777216);
}

fn get_mixed_radix_inline_power2(len: usize) -> Arc<dyn Fft<f32> + Send + Sync> {
    match len {
        8 => Arc::new(Butterfly8::new(FftDirection::Forward)),
        16 => Arc::new(Butterfly16::new(FftDirection::Forward)),
        32 => Arc::new(Butterfly32::new(FftDirection::Forward)),
        _ => {
            let zeroes = len.trailing_zeros();
            assert!(zeroes.is_multiple_of(2));
            let half_zeroes = zeroes / 2;
            let inner = get_mixed_radix_inline_power2(1 << half_zeroes);
            Arc::new(MixedRadix::new(Arc::clone(&inner), inner).expect("valid transform"))
        }
    }
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length, specific to Rader's algorithm
fn bench_mixed_radix_inline_power2(b: &mut Bencher, len: usize) {
    let fft = get_mixed_radix_inline_power2(len);

    let mut buffer = vec![Zero::zero(); len];
    let mut scratch = vec![Zero::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn mixed_radix_power2_inline_00000256(b: &mut Bencher) {
    bench_mixed_radix_inline_power2(b, 256);
}
fn mixed_radix_power2_inline_00001024(b: &mut Bencher) {
    bench_mixed_radix_inline_power2(b, 1024);
}
fn mixed_radix_power2_inline_00004096(b: &mut Bencher) {
    bench_mixed_radix_inline_power2(b, 4096);
}
fn mixed_radix_power2_inline_00065536(b: &mut Bencher) {
    bench_mixed_radix_inline_power2(b, 65536);
}
fn mixed_radix_power2_inline_01048576(b: &mut Bencher) {
    bench_mixed_radix_inline_power2(b, 1048576);
}
fn mixed_radix_power2_inline_16777216(b: &mut Bencher) {
    bench_mixed_radix_inline_power2(b, 16777216);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length
fn bench_butterfly32(b: &mut Bencher, len: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let fft: Arc<dyn Fft<f32> + Send + Sync> = planner
        .plan_fft_forward(len)
        .expect("valid transform dimensions");

    let mut buffer = vec![
        Complex::zero();
        len.checked_mul(10)
            .expect("ten test signals fit in one buffer")
    ];
    let mut scratch = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn butterfly32_02(b: &mut Bencher) {
    bench_butterfly32(b, 2);
}
fn butterfly32_03(b: &mut Bencher) {
    bench_butterfly32(b, 3);
}
fn butterfly32_04(b: &mut Bencher) {
    bench_butterfly32(b, 4);
}
fn butterfly32_05(b: &mut Bencher) {
    bench_butterfly32(b, 5);
}
fn butterfly32_06(b: &mut Bencher) {
    bench_butterfly32(b, 6);
}
fn butterfly32_07(b: &mut Bencher) {
    bench_butterfly32(b, 7);
}
fn butterfly32_08(b: &mut Bencher) {
    bench_butterfly32(b, 8);
}
fn butterfly32_09(b: &mut Bencher) {
    bench_butterfly32(b, 9);
}
fn butterfly32_11(b: &mut Bencher) {
    bench_butterfly32(b, 11);
}
fn butterfly32_12(b: &mut Bencher) {
    bench_butterfly32(b, 12);
}
fn butterfly32_16(b: &mut Bencher) {
    bench_butterfly32(b, 16);
}
fn butterfly32_24(b: &mut Bencher) {
    bench_butterfly32(b, 24);
}
fn butterfly32_27(b: &mut Bencher) {
    bench_butterfly32(b, 27);
}
fn butterfly32_32(b: &mut Bencher) {
    bench_butterfly32(b, 32);
}
fn butterfly32_36(b: &mut Bencher) {
    bench_butterfly32(b, 36);
}
fn butterfly32_48(b: &mut Bencher) {
    bench_butterfly32(b, 48);
}
fn butterfly32_54(b: &mut Bencher) {
    bench_butterfly32(b, 54);
}
fn butterfly32_64(b: &mut Bencher) {
    bench_butterfly32(b, 64);
}
fn butterfly32_72(b: &mut Bencher) {
    bench_butterfly32(b, 72);
}
fn butterfly32_128(b: &mut Bencher) {
    bench_butterfly32(b, 128);
}
fn butterfly32_256(b: &mut Bencher) {
    bench_butterfly32(b, 256);
}
fn butterfly32_512(b: &mut Bencher) {
    bench_butterfly32(b, 512);
}

/// Times just the FFT execution (not allocation and pre-calculation)
/// for a given length
fn bench_butterfly64(b: &mut Bencher, len: usize) {
    let mut planner = wavegraph_fft::FftPlanner::new();
    let fft: Arc<dyn Fft<f64> + Send + Sync> = planner
        .plan_fft_forward(len)
        .expect("valid transform dimensions");

    let mut buffer = vec![
        Complex::zero();
        len.checked_mul(10)
            .expect("ten test signals fit in one buffer")
    ];
    let mut scratch = vec![Complex::zero(); fft.get_inplace_scratch_len()];
    b.iter(|| {
        fft.process_with_scratch(&mut buffer, &mut scratch)
            .expect("valid transform dimensions");
    });
}

fn butterfly64_02(b: &mut Bencher) {
    bench_butterfly64(b, 2);
}
fn butterfly64_03(b: &mut Bencher) {
    bench_butterfly64(b, 3);
}
fn butterfly64_04(b: &mut Bencher) {
    bench_butterfly64(b, 4);
}
fn butterfly64_05(b: &mut Bencher) {
    bench_butterfly64(b, 5);
}
fn butterfly64_06(b: &mut Bencher) {
    bench_butterfly64(b, 6);
}
fn butterfly64_07(b: &mut Bencher) {
    bench_butterfly64(b, 7);
}
fn butterfly64_08(b: &mut Bencher) {
    bench_butterfly64(b, 8);
}
fn butterfly64_09(b: &mut Bencher) {
    bench_butterfly64(b, 9);
}
fn butterfly64_11(b: &mut Bencher) {
    bench_butterfly64(b, 11);
}
fn butterfly64_12(b: &mut Bencher) {
    bench_butterfly64(b, 12);
}
fn butterfly64_16(b: &mut Bencher) {
    bench_butterfly64(b, 16);
}
fn butterfly64_18(b: &mut Bencher) {
    bench_butterfly64(b, 18);
}
fn butterfly64_24(b: &mut Bencher) {
    bench_butterfly64(b, 24);
}
fn butterfly64_27(b: &mut Bencher) {
    bench_butterfly64(b, 27);
}
fn butterfly64_32(b: &mut Bencher) {
    bench_butterfly64(b, 32);
}
fn butterfly64_36(b: &mut Bencher) {
    bench_butterfly64(b, 36);
}
fn butterfly64_64(b: &mut Bencher) {
    bench_butterfly64(b, 64);
}
fn butterfly64_128(b: &mut Bencher) {
    bench_butterfly64(b, 128);
}
fn butterfly64_256(b: &mut Bencher) {
    bench_butterfly64(b, 256);
}
fn butterfly64_512(b: &mut Bencher) {
    bench_butterfly64(b, 512);
}

fn criterion_benchmark(c: &mut Criterion) {
    config::register_benchmarks!(
        c,
        planned32_p2_00000064,
        planned32_p2_00000128,
        planned32_p2_00000256,
        planned32_p2_00000512,
        planned32_p2_00001024,
        planned32_p2_00002048,
        planned32_p2_00004096,
        planned32_p2_00016384,
        planned32_p2_00065536,
        planned32_p2_01048576,
        planned32_p2_16777216,
        planned32_p5_00125,
        planned32_p5_00625,
        planned32_p5_03125,
        planned32_p5_15625,
        planned32_p7_00343,
        planned32_p7_02401,
        planned32_p7_16807,
        planned32_prime_0005,
        planned32_prime_0017,
        planned32_prime_0149,
        planned32_prime_0151,
        planned32_prime_0251,
        planned32_prime_0257,
        planned32_prime_1009,
        planned32_prime_1201,
        planned32_prime_2017,
        planned32_prime_2879,
        planned32_prime_32767,
        planned32_prime_65521,
        planned32_prime_65537,
        planned32_prime_746483,
        planned32_prime_746497,
        planned32_primepower_044521,
        planned32_primepower_160801,
        planned32_composite_024576,
        planned32_composite_020736,
        planned32_composite_032192,
        planned32_composite_024028,
        planned32_composite_005472,
        planned32_composite_030270,
        planned32_composite_000018,
        planned32_composite_000360,
        planned32_composite_001200,
        planned32_composite_044100,
        planned32_composite_048000,
        planned32_composite_046656,
        planned32_composite_100000,
        planned64_p2_00000064,
        planned64_p2_00000128,
        planned64_p2_00000256,
        planned64_p2_00000512,
        planned64_p2_00001024,
        planned64_p2_00002048,
        planned64_p2_00004096,
        planned64_p2_00016384,
        planned64_p2_00065536,
        planned64_p2_01048576,
        planned64_p5_00125,
        planned64_p5_00625,
        planned64_p5_03125,
        planned64_p5_15625,
        planned64_p7_00343,
        planned64_p7_02401,
        planned64_p7_16807,
        planned64_prime_0005,
        planned64_prime_0017,
        planned64_prime_0149,
        planned64_prime_0151,
        planned64_prime_0251,
        planned64_prime_0257,
        planned64_prime_1009,
        planned64_prime_2017,
        planned64_prime_2879,
        planned64_prime_32767,
        planned64_prime_65521,
        planned64_prime_65537,
        planned64_prime_746483,
        planned64_prime_746497,
        planned64_primepower_044521,
        planned64_primepower_160801,
        planned64_composite_024576,
        planned64_composite_020736,
        planned64_composite_032192,
        planned64_composite_024028,
        planned64_composite_030270,
        planned64_composite_000018,
        planned64_composite_000360,
        planned64_composite_044100,
        planned64_composite_048000,
        planned64_composite_046656,
        planned64_composite_100000,
        good_thomas_0002_3,
        good_thomas_0003_4,
        good_thomas_0004_5,
        good_thomas_0007_32,
        good_thomas_0032_27,
        good_thomas_0256_243,
        good_thomas_2048_3,
        good_thomas_2048_2187,
        good_thomas_64_0002_3,
        good_thomas_64_0003_4,
        good_thomas_64_0004_5,
        good_thomas_64_0007_32,
        good_thomas_64_0032_27,
        good_thomas_64_0256_243,
        good_thomas_64_2048_3,
        good_thomas_64_2048_2187,
        good_thomas_setup_0002_3,
        good_thomas_setup_0003_4,
        good_thomas_setup_0004_5,
        good_thomas_setup_0007_32,
        good_thomas_setup_0032_27,
        good_thomas_setup_0256_243,
        good_thomas_setup_2048_3,
        good_thomas_setup_2048_2187,
        setup_mixed_radix_0002_3,
        setup_mixed_radix_0003_4,
        setup_mixed_radix_0004_5,
        setup_mixed_radix_0007_32,
        setup_mixed_radix_0032_27,
        setup_mixed_radix_0256_243,
        setup_mixed_radix_2048_3,
        setup_mixed_radix_2048_2187,
        setup_small_mixed_radix_0002_3,
        setup_small_mixed_radix_0003_4,
        setup_small_mixed_radix_0004_5,
        setup_small_mixed_radix_0007_32,
        setup_small_mixed_radix_0032_27,
        mixed_radix_0002_3,
        mixed_radix_0003_4,
        mixed_radix_0004_5,
        mixed_radix_0007_32,
        mixed_radix_0032_27,
        mixed_radix_0256_243,
        mixed_radix_2048_3,
        mixed_radix_2048_2187,
        mixed_radix_64_0002_3,
        mixed_radix_64_0003_4,
        mixed_radix_64_0004_5,
        mixed_radix_64_0007_32,
        mixed_radix_64_0032_27,
        mixed_radix_64_0256_243,
        mixed_radix_64_2048_3,
        mixed_radix_64_2048_2187,
        mixed_radix_small_0002_3,
        mixed_radix_small_0003_4,
        mixed_radix_small_0004_5,
        mixed_radix_small_0007_32,
        mixed_radix_small_64_0002_3,
        mixed_radix_small_64_0003_4,
        mixed_radix_small_64_0004_5,
        mixed_radix_small_64_0007_32,
        good_thomas_small_0002_3,
        good_thomas_small_0003_4,
        good_thomas_small_0004_5,
        good_thomas_small_0007_32,
        good_thomas_small_64_0002_3,
        good_thomas_small_64_0003_4,
        good_thomas_small_64_0004_5,
        good_thomas_small_64_0007_32,
        raders_fft_scalar_prime_0005,
        raders_fft_scalar_prime_0017,
        raders_fft_scalar_prime_0149,
        raders_fft_scalar_prime_0151,
        raders_fft_scalar_prime_0251,
        raders_fft_scalar_prime_0257,
        raders_fft_scalar_prime_1009,
        raders_fft_scalar_prime_2017,
        raders_fft_scalar_prime_12289,
        raders_fft_scalar_prime_18433,
        raders_fft_scalar_prime_65521,
        raders_fft_scalar_prime_65537,
        raders_fft_scalar_prime_746483,
        raders_fft_scalar_prime_746497,
        bench_bluesteins_scalar_prime_0005,
        bench_bluesteins_scalar_prime_0017,
        bench_bluesteins_scalar_prime_0149,
        bench_bluesteins_scalar_prime_0151,
        bench_bluesteins_scalar_prime_0251,
        bench_bluesteins_scalar_prime_0257,
        bench_bluesteins_scalar_prime_1009,
        bench_bluesteins_scalar_prime_2017,
        bench_bluesteins_scalar_prime_32767,
        bench_bluesteins_scalar_prime_65521,
        bench_bluesteins_scalar_prime_65537,
        bench_bluesteins_scalar_prime_746483,
        bench_bluesteins_scalar_prime_746497,
        radix4_64,
        radix4_256,
        radix4_1024,
        radix4_65536,
        radix4_1048576,
        mixed_radix_power2_00000256,
        mixed_radix_power2_00001024,
        mixed_radix_power2_00004096,
        mixed_radix_power2_00065536,
        mixed_radix_power2_01048576,
        mixed_radix_power2_16777216,
        mixed_radix_power2_inline_00000256,
        mixed_radix_power2_inline_00001024,
        mixed_radix_power2_inline_00004096,
        mixed_radix_power2_inline_00065536,
        mixed_radix_power2_inline_01048576,
        mixed_radix_power2_inline_16777216,
        butterfly32_02,
        butterfly32_03,
        butterfly32_04,
        butterfly32_05,
        butterfly32_06,
        butterfly32_07,
        butterfly32_08,
        butterfly32_09,
        butterfly32_11,
        butterfly32_12,
        butterfly32_16,
        butterfly32_24,
        butterfly32_27,
        butterfly32_32,
        butterfly32_36,
        butterfly32_48,
        butterfly32_54,
        butterfly32_64,
        butterfly32_72,
        butterfly32_128,
        butterfly32_256,
        butterfly32_512,
        butterfly64_02,
        butterfly64_03,
        butterfly64_04,
        butterfly64_05,
        butterfly64_06,
        butterfly64_07,
        butterfly64_08,
        butterfly64_09,
        butterfly64_11,
        butterfly64_12,
        butterfly64_16,
        butterfly64_18,
        butterfly64_24,
        butterfly64_27,
        butterfly64_32,
        butterfly64_36,
        butterfly64_64,
        butterfly64_128,
        butterfly64_256,
        butterfly64_512,
    );
}

criterion_group! {
    name = benches;
    config = config::fast();
    targets = criterion_benchmark
}
criterion_main!(benches);
