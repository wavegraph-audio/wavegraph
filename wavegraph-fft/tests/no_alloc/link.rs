//! Link a bare-metal consumer with no global allocator. This is built by
//! rustc in CI against the `mdct` build because Cargo test targets
//! pull in the host test harness.

#![no_std]
#![no_main]

use core::{hint::black_box, panic::PanicInfo};
use wavegraph_fft::dct::fixed::{dct2_32, dct4_6, dct4_18};
use wavegraph_fft::{
    Fft, FftDirection, RealFft, TwiddleTable,
    algorithm::{
        Radix2,
        butterflies::{Butterfly8, Butterfly9},
    },
    dct::{Dct2, Dct4ViaFft, algorithm::type2and3_butterflies::Type2And3Butterfly16},
    mdct::{Mdct, MdctViaDct4, fill_imdct_rotations, imdct_with_scratch, window_fn::Window},
    num_complex::Complex32,
};

// All three plans share one read-only table, including the shorter FFTs.
static ROOTS: TwiddleTable<f32, 1024> = TwiddleTable::<f32, 1024>::new();

// SAFETY: this is the sole entry symbol of the standalone link test.
#[unsafe(no_mangle)]
pub extern "C" fn fft_probe() -> ! {
    let mut block = [Complex32::default(); 1025];
    let forward = Radix2::from_table(1024, FftDirection::Forward, &ROOTS).expect("valid table");
    let inverse = forward.with_direction(FftDirection::Inverse);
    let real = RealFft::from_table(2048, &ROOTS).expect("valid table");
    let short = Butterfly8::new(FftDirection::Forward);

    // Exercise a fixed cosine transform and an 18-bin synthesis block.
    // The window, rotations, and scratch all belong to the consumer.
    let fixed = Type2And3Butterfly16::<f32>::new();
    let fft = Butterfly9::new(FftDirection::Forward);
    let mut rotations = [Complex32::default(); 9];
    let dct = Dct4ViaFft::new(&fft, &mut rotations).expect("valid transform");
    let mut window = [0.0; 36];
    Window::Sine.fill_invertible(&mut window);
    let mdct = MdctViaDct4::borrowed(&dct, &window).expect("valid transform");
    let mut bins = [0.0; 18];
    let mut samples = [0.0; 36];
    let mut scratch = [0.0; 36];

    let mut phases = [Complex32::default(); 16];
    fill_imdct_rotations(&mut phases, 1.0);
    let mut spectrum = [0.0; 32];
    let mut raw = [0.0; 64];

    loop {
        dct4_6(black_box(&[0.0; 6]), black_box(&mut [0.0; 6]));
        dct4_18(black_box(&bins), black_box(&mut [0.0; 18]));
        dct2_32(black_box(&[0.0; 32]), &mut spectrum);
        imdct_with_scratch(
            &spectrum,
            &mut raw,
            &mut block[..16],
            &phases,
            ROOTS.as_slice(),
        ).expect("valid transform");
        black_box(&raw);

        forward.process(black_box(&mut block[..1024])).expect("valid transform dimensions");
        inverse.process(&mut block[..1024]).expect("valid transform dimensions");
        short.process_with_scratch(&mut block[..1024], &mut []).expect("valid transform dimensions");
        black_box(&block);
        real.forward_packed(black_box(&mut block), &mut []).expect("valid transform dimensions");
        real.inverse_packed(&mut block, &mut []).expect("valid transform dimensions");
        black_box(&block);
        fixed.process_dct2_with_scratch(black_box(&mut bins[..16]), &mut []).expect("valid transform dimensions");
        let (a, b) = samples.split_at_mut(18);
        mdct.process_imdct_with_scratch(&bins, a, b, &mut scratch).expect("valid transform dimensions");
        mdct.process_mdct_with_scratch(a, b, &mut bins, &mut scratch).expect("valid transform dimensions");
        black_box(&bins);
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
