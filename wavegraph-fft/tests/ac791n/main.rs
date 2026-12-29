//! Exercise the hardware planning and conversion code with integer I/O.

#[cfg(feature = "dct")]
mod cosine;
mod model;

use model::{Config, Mock};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;
use wavegraph_fft::{
    FftDirection::{Forward, Inverse},
    ac791n::{ComplexFft, Error, RealFft},
    num_complex::Complex32,
};

// Only the FFT tests select real plans. DJFM shares the complex model.
impl Config {
    fn real(n: usize, inverse: bool) -> Option<Self> {
        (Self::SHARED.contains(&n) && (n != 960 || inverse)).then_some(Self {
            n,
            real: true,
            inverse,
        })
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn forward_engine_reuses_commands_for_codec_windows() {
    use wavegraph_fft::{ForwardFft, ac791n::ForwardEngine};

    let mut device = Mock::default();
    let plan = |n, direction| ComplexFft::new(n, direction, Config::complex).expect("supported");
    let plans = [plan(512, Forward), plan(64, Forward)];
    assert_eq!(
        ForwardEngine::new(&[plan(64, Inverse)], &mut device).err(),
        Some(Error::InvalidDirection)
    );
    device.words.truncate(1023);
    assert_eq!(
        ForwardEngine::new(&plans, &mut device).err(),
        Some(Error::Storage)
    );
    device.words.push(0);
    let mut fft = ForwardEngine::new(&plans, &mut device).expect("exact capacity");
    assert!(fft.supports(512) && fft.supports(64) && !fft.supports(128));
    let mut data = [Complex32::from(1.0); 512];
    assert_eq!(fft.forward(&mut data[..128]), Err(Error::Length));
    assert_eq!(data, [Complex32::from(1.0); 512]);
    for n in [64, 512] {
        data.fill(Complex32::default());
        data[0].re = 1.0;
        fft.forward(&mut data[..n]).expect("forward impulse");
        assert!(data[..n].iter().all(|&bin| bin == Complex32::from(1.0)));
    }
    assert_eq!(device.calls, 2);
    device.fail = true;
    let mut fft = ForwardEngine::new(&plans, &mut device).expect("reborrow");
    let before = data;
    assert_eq!(fft.forward(&mut data), Err(Error::Engine(())));
    assert_eq!(data, before);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn packed_real_engine_shares_exact_capacity_in_both_directions() {
    use wavegraph_fft::{PackedRealFft, ac791n::PackedRealEngine};

    let plan = RealFft::new(20, Config::real).expect("real FFT");
    let mut device = Mock::default();
    device.words.truncate(21);
    assert_eq!(
        PackedRealEngine::new(plan, &mut device).err(),
        Some(Error::Storage)
    );
    device.words.push(0);
    let mut fft = PackedRealEngine::new(plan, &mut device).expect("exact capacity");
    assert_eq!(fft.bins_len(), 11);

    // A unit impulse at sample one rotates by -pi/2 in bin N/4.
    // The mixed-radix inverse must restore a gain of 20 even though
    // the raw engine divides by 16.
    let mut bins = [Complex32::default(); 11];
    bins[0].im = 1.0;
    let original = bins;
    assert_eq!(fft.forward_packed(&mut bins[..10]), Err(Error::Length));
    assert_eq!(bins, original);
    fft.forward_packed(&mut bins).expect("analysis");
    assert_eq!(bins[5], Complex32::new(0.0, -1.0));
    fft.inverse_packed(&mut bins).expect("synthesis");
    assert!((bins[0].im - 20.0).abs() < 1e-5);
    assert_eq!(bins[10], Complex32::default());
    assert_eq!(device.calls, 2);

    device.fail = true;
    let mut fft = PackedRealEngine::new(plan, &mut device).expect("reborrow");
    let before = bins;
    assert_eq!(fft.forward_packed(&mut bins), Err(Error::Engine(())));
    assert_eq!(bins, before);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn raw_mixed_radix_gains_are_removed_once() {
    let mut engine = Mock::default();
    for n in [15_u16, 32, 128, 160, 240] {
        let len = usize::from(n);
        let f = ComplexFft::new(len, Forward, Config::complex).expect("complex FFT");
        let i = ComplexFft::new(len, Inverse, Config::complex).expect("complex inverse");
        for amplitude in [1.0_f32 / 65536.0, 0.75, 262144.0] {
            // A delayed imaginary impulse produces a clockwise rotation
            // starting at +i. Its inverse has peak N regardless of radix.
            let mut data = vec![Complex32::default(); len];
            data[1].im = amplitude;
            f.process(&mut engine, &mut data).expect("analysis");
            for (k, z) in (0..n).zip(&data) {
                let phase = core::f32::consts::TAU * f32::from(k) / f32::from(n);
                let (s, c) = phase.sin_cos();
                assert!((z.re / amplitude - s).hypot(z.im / amplitude - c) < 5e-6);
            }
            i.process(&mut engine, &mut data).expect("synthesis");
            for (j, z) in data.iter().enumerate() {
                let gain = amplitude * f32::from(n);
                let expected = if j == 1 { 1.0 } else { 0.0 };
                assert!((z.re / gain).hypot(z.im / gain - expected) < 5e-6);
            }
        }
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn native_real_layout_and_endpoints() {
    let mut engine = Mock::default();
    for n in [20_u16, 128, 160, 240, 2048] {
        let plan = RealFft::new(usize::from(n), Config::real).expect("real FFT");
        let m = usize::from(n) / 2;
        let mut data = vec![Complex32::new(0.75, -0.25); plan.bins_len()];
        data[m] = Complex32::new(f32::NAN, f32::NAN);
        plan.forward_packed(&mut engine, &mut data)
            .expect("real analysis");

        // Adjacent samples contain DC = 1/4 and Nyquist = 1/2.
        // The latter must participate in the inverse scale selection.
        let n = f32::from(n);
        assert_eq!(data[0], Complex32::from(n * 0.25));
        assert_eq!(data[m], Complex32::from(n * 0.5));
        data[0].im = f32::NAN;
        data[m].im = f32::INFINITY;
        plan.inverse_packed(&mut engine, &mut data)
            .expect("real synthesis");
        assert_eq!(data[m], Complex32::default());
        for z in &data[..m] {
            assert!((z.re / n - 0.75).hypot(z.im / n + 0.25) < 1e-5);
        }
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn dense_frames_leave_headroom_when_rounding_up() {
    let mut engine = Mock::default();
    let fft = ComplexFft::new(128, Forward, Config::complex).expect("complex FFT");
    // Just below 2, rounding after scaling can reach the next power
    // of two. Coherent addition puts every sample into the DC bin.
    let peak = f32::from_bits(0x3fff_ffff);
    let mut block = [Complex32::new(peak, -peak); 128];
    fft.process(&mut engine, &mut block).expect("full scale");
    assert!((block[0].re - 256.0).abs() < 1e-4);
    assert!((block[0].im + 256.0).abs() < 1e-4);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn sparse_frames_keep_quiet_components() {
    let mut engine = Mock::default();
    let fft = ComplexFft::new(512, Forward, Config::complex).expect("complex FFT");
    let mut block = [Complex32::default(); 512];
    block[0].re = 1.0;
    // Peak-only scaling for a dense frame would round this lane to zero.
    let quiet = 1.0 / 1048576.0;
    block[1].im = quiet;
    fft.process(&mut engine, &mut block).expect("sparse frame");
    assert_eq!(block[0].im, quiet);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn rounding_cannot_push_real_dc_to_the_960_point_limit() {
    let mut engine = Mock::default();
    // Keep the historical arithmetic regression even though the BSP
    // excludes this direction on silicon.
    let plan = RealFft::new(960, |n, inverse| {
        Some(Config {
            n,
            real: true,
            inverse,
        })
    })
    .expect("model only");
    let mut block = vec![Complex32::default(); plan.bins_len()];

    // With a scale of 2^18 the first 32 lanes land halfway between
    // integers. The sum before rounding is 2^27 - 16. Rounding those
    // ties up to the even integer 262144 would put DC exactly at 2^27.
    let tie = 1.0 - 1.0 / 524288.0;
    block[..16].fill(Complex32::new(tie, tie));
    block[16..256].fill(Complex32::new(1.0, 1.0));
    plan.forward_packed(&mut engine, &mut block).expect("DC");
    assert!((block[0].re - 512.0).abs() < 0.001);
    assert_eq!(block[0].im, 0.0);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn rounding_cannot_exhaust_headroom_at_power_of_two_lengths() {
    let mut engine = Mock::default();
    let plan = RealFft::new(1024, Config::real).expect("real FFT");
    // Just below unity, the peak bound alone could round every lane
    // up to 2^17. Alternating signs concentrate that sum at Nyquist.
    let peak = f32::from_bits(0x3f7f_ffff);
    let mut block = vec![Complex32::new(peak, -peak); plan.bins_len()];
    plan.forward_packed(&mut engine, &mut block)
        .expect("Nyquist");
    assert!((block[512].re - 1024.0).abs() < 0.001);
    assert_eq!(block[512].im, 0.0);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn rejected_jobs_and_silence() {
    // The 9-point MP3 kernel stays in software. Even 96 has no SDK
    // schedule despite factoring into powers of two and three.
    for n in [0, 9, 96, 4096] {
        assert!(ComplexFft::new(n, Forward, Config::complex).is_none());
        assert!(RealFft::new(n, Config::real).is_none());
    }
    let fft = RealFft::new(128, Config::real).expect("supported");
    let mut engine = Mock::default();
    let mut data = [Complex32::default(); 65];
    data[64].im = f32::NAN;
    fft.forward_packed(&mut engine, &mut data).expect("silence");
    assert_eq!(data, [Complex32::default(); 65]);
    assert_eq!(
        fft.forward_packed(&mut engine, &mut data[..64]),
        Err(Error::Length)
    );
    data[1].im = f32::INFINITY;
    assert_eq!(
        fft.forward_packed(&mut engine, &mut data),
        Err(Error::NonFinite)
    );
    data[1].im = f32::MIN_POSITIVE;
    assert_eq!(
        fft.forward_packed(&mut engine, &mut data),
        Err(Error::Underflow)
    );
    data[1].im = 1.0;
    let original = data;
    engine.words.truncate(129);
    assert_eq!(
        fft.forward_packed(&mut engine, &mut data),
        Err(Error::Storage)
    );
    assert_eq!(engine.calls, 0);
    engine.words.push(0);
    engine.fail = true;
    assert_eq!(
        fft.forward_packed(&mut engine, &mut data),
        Err(Error::Engine(()))
    );
    assert_eq!(data, original);
    assert_eq!(engine.calls, 1);
}

#[cfg(feature = "dct")]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn type_four_uses_a_half_length_forward_fft() {
    use wavegraph_fft::ac791n::Dct4;
    let mut engine = Mock::default();
    for n in [30_u16, 64, 256, 320, 480] {
        let m = usize::from(n) / 2;
        let mut roots = vec![Complex32::default(); m];
        let inverse = ComplexFft::new(m, Inverse, Config::complex).expect("inverse");
        assert_eq!(
            Dct4::new(inverse, &mut roots).err(),
            Some(wavegraph_fft::TransformError::InvalidDirection)
        );
        let fft = ComplexFft::new(m, Forward, Config::complex).expect("forward");
        let plan = Dct4::new(fft, &mut roots).expect("DCT-IV");
        let mut work = vec![Complex32::default(); plan.get_scratch_len()];
        let mut data = vec![0.0; usize::from(n)];
        data[3] = 1.0;
        plan.dct4(&mut engine, &mut data, &mut work)
            .expect("analysis");
        for (k, &x) in (0..n).zip(&data) {
            let phase = core::f32::consts::PI * 3.5 * (f32::from(k) + 0.5) / f32::from(n);
            assert!((x - phase.cos()).abs() < 1e-5);
        }
        plan.dct4(&mut engine, &mut data, &mut work)
            .expect("synthesis");
        for (j, &x) in data.iter().enumerate() {
            let expected = if j == 3 { 1.0 } else { 0.0 };
            assert!((x * 2.0 / f32::from(n) - expected).abs() < 1e-5);
        }
    }
    assert_eq!(engine.calls, 10);
}

#[cfg(feature = "mdct")]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn overlap_reconstructs_the_middle_block() {
    use wavegraph_fft::{ac791n::Dct4, mdct::window_fn::Window};
    let fft = ComplexFft::new(80, Forward, Config::complex).expect("forward");
    let mut roots = [Complex32::default(); 80];
    let plan = Dct4::new(fft, &mut roots).expect("DCT-IV");
    let mut window = [0.0; 320];
    Window::Sine.fill_invertible(&mut window);
    let mut work = [Complex32::default(); 80];
    let mut bins = [0.0; 160];
    let input: Vec<_> = (0..480_u16).map(|j| (f32::from(j) * 0.13).sin()).collect();
    let mut output = [0.0; 480];
    let mut engine = Mock::default();
    // Reject short scratch before the fold writes to the coefficient buffer.
    assert_eq!(
        plan.mdct(
            &mut engine,
            &window,
            &input[..320],
            &mut bins,
            &mut work[..79]
        ),
        Err(Error::InsufficientScratch)
    );
    assert_eq!(bins, [0.0; 160]);
    assert_eq!(engine.calls, 0);
    for range in [0..320, 160..480] {
        plan.mdct(
            &mut engine,
            &window,
            &input[range.clone()],
            &mut bins,
            &mut work,
        )
        .expect("MDCT");
        plan.imdct(
            &mut engine,
            &window,
            &mut bins,
            &mut output[range],
            &mut work,
        )
        .expect("IMDCT");
    }
    for (x, y) in input[160..320].iter().zip(&output[160..320]) {
        assert!((x - y).abs() < 1e-4);
    }
    assert_eq!(engine.calls, 4);
}

#[cfg(feature = "mdct")]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn unwindowed_inverse_can_retry_after_engine_failure() {
    use wavegraph_fft::mdct::{
        fill_fft_roots, fill_imdct_rotations, imdct_with_scratch, try_imdct_with_fft,
    };

    // An AAC short window has 128 spectral coefficients. Compare the
    // integer engine model against the same rotations in software.
    let plan = ComplexFft::new(64, Forward, Config::complex).expect("short FFT");
    let mut engine = Mock::default();
    let mut bins = [0.0; 128];
    bins[1] = 0.75;
    bins[116] = -0.25;
    let mut phases = [Complex32::default(); 64];
    let mut work = [Complex32::default(); 64];
    fill_imdct_rotations(&mut phases, 1.0 / 256.0);
    let mut out = [3.0; 256];

    // A failed submission must leave the whole output untouched.
    engine.fail = true;
    let result = try_imdct_with_fft(&bins, &mut out, &mut work, &phases, |z| {
        plan.process(&mut engine, z)
    });
    assert_eq!(
        result,
        Err(wavegraph_fft::TransformError::Backend(Error::Engine(())))
    );
    assert_eq!(out, [3.0; 256]);

    let mut roots = [Complex32::default(); 32];
    fill_fft_roots(&mut roots);
    let mut reference = [0.0; 256];
    imdct_with_scratch(&bins, &mut reference, &mut work, &phases, &roots).expect("reference IMDCT");

    // A fresh engine can run the exact same job. Allow for integer
    // input and output quantization relative to the AAC gain.
    let mut fresh = Mock::default();
    try_imdct_with_fft(&bins, &mut out, &mut work, &phases, |z| {
        plan.process(&mut fresh, z)
    })
    .expect("AAC short window");
    assert_eq!(fresh.calls, 1);
    for (actual, expected) in out.into_iter().zip(reference) {
        assert!((actual - expected).abs() < 2e-7);
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn timeout_blocks_even_a_silent_retry() {
    use wavegraph_fft::ac791n::Engine;

    struct Driver {
        words: [i32; 22],
        reads: usize,
        poisoned: bool,
    }

    impl Engine<Config> for Driver {
        type Error = &'static str;

        fn words(&mut self) -> Result<&mut [i32], Self::Error> {
            self.reads += 1;
            if self.poisoned {
                return Err("poisoned");
            }
            Ok(&mut self.words)
        }

        fn run(&mut self, _: Config) -> Result<(), Self::Error> {
            assert!(!self.poisoned);
            self.poisoned = true;
            Err("timeout")
        }
    }

    let plan = RealFft::new(20, Config::real).expect("supported");
    let mut driver = Driver {
        words: [0; 22],
        reads: 0,
        poisoned: false,
    };
    let mut frame = [Complex32::new(1.0, -1.0); 11];
    let before = frame;
    assert_eq!(
        plan.forward_packed(&mut driver, &mut frame),
        Err(Error::Engine("timeout"))
    );
    assert_eq!(frame, before);
    assert_eq!(driver.reads, 1); // No attempt to read back after timeout.

    // Simulate a late DMA write. A silent job still needs permission
    // to clear the buffer, even though it never starts the peripheral.
    driver.words.fill(42);
    frame.fill(Complex32::default());
    frame[10].re = 9.0; // Output-only slot must also survive the error.
    assert_eq!(
        plan.forward_packed(&mut driver, &mut frame),
        Err(Error::Engine("poisoned"))
    );
    assert_eq!(driver.reads, 2);
    assert_eq!(driver.words, [42; 22]);
    assert_eq!(frame[10].re, 9.0);
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn mismatched_commands_never_become_jobs() {
    assert!(ComplexFft::new(10, Inverse, Config::complex).is_none());
    assert!(ComplexFft::new(10, Forward, Config::complex).is_some());
    assert!(RealFft::new(960, Config::real).is_none());
    assert!(ComplexFft::new(960, Forward, Config::complex).is_some());
    assert!(RealFft::new(64, Config::complex).is_none());
    assert!(ComplexFft::new(64, Forward, Config::real).is_none());
    assert!(ComplexFft::new(64, Inverse, |n, _| Config::complex(n, false)).is_none());
    assert!(ComplexFft::new(64, Forward, |_, i| Config::complex(128, i)).is_none());
    for wrong in [false, true] {
        assert!(
            RealFft::new(64, |n, i| Config::real(n, if i == wrong { !i } else { i })).is_none()
        );
        assert!(
            RealFft::new(64, |n, i| Config::real(if i == wrong { 128 } else { n }, i)).is_none()
        );
        assert!(
            RealFft::new(64, |n, i| if i == wrong {
                Config::complex(n, i)
            } else {
                Config::real(n, i)
            })
            .is_none()
        );
    }
}
