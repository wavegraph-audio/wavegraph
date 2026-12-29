//! Run the same audio and storage checks for both window sizes.

use super::*;

// Opposite polarity cancels in a mono sum. A shared phase rotation
// must keep both the pitch and the cancellation intact.
#[test]
#[allow(clippy::cast_possible_truncation, reason = "Test tone peaks at 10000.")]
fn independent_clocks_preserve_a_stereo_tone() {
    let mut work = Workspace::new();
    let mut fft = Software::new();
    let mut stream = PhaseVocoder::new();
    let hop = u64::try_from(HOP).expect("hop");
    for (tempo, shift) in [(0.88, 2), (1.12, -2), (1., 0)] {
        let rates = Rates::new(tempo, shift).expect("supported rates");
        let frequency = core::f64::consts::TAU * 440. / 44_100.;
        let target = frequency * libm::pow(2., f64::from(shift) / 12.);
        let mut position = u64::try_from(MARGIN).expect("margin") << 16;
        let mut wave = [0.0_f64; 2];
        let mut n = 0_u32;
        stream.reset();
        for h in 0..40 {
            let frame = u32::try_from(position >> 16).expect("source");
            let pcm = core::array::from_fn(|i| {
                let x = frame + u32::try_from(i).expect("index")
                    - u32::try_from(MARGIN).expect("margin");
                let y = (10_000. * libm::sin(frequency * f64::from(x))) as i16;
                [y, -y]
            });
            let input = Input {
                pcm: &pcm,
                frame,
                fraction: u16::try_from(position & 65535).expect("fraction"),
                rates,
            };
            let ready = stream.process(&mut work, &mut fft, input).expect("FFT");
            position += u64::from(rates.source_step()) * hop;
            assert_eq!(ready, h >= 4);
            assert_eq!(stream.first_output(), h == 4);
            let mut samples = [[1; 2]; HOP + 1];
            // A partial read and an oversized one must consume exactly one hop.
            let count = stream.render(&mut samples[..13]);
            assert_eq!(count, if ready { 13 } else { 0 });
            let written = count + stream.render(&mut samples[count..]);
            assert_eq!(written, if ready { HOP } else { 0 });
            assert_eq!(stream.render(&mut samples), 0);
            assert_eq!(samples[written], [1; 2]);

            // Project the output onto sine and cosine at the intended
            // pitch. A sinusoid of amplitude A contributes A*n/2 to
            // the magnitude, up to the partial cycle at either edge.
            for &[l, r] in &samples[..written] {
                assert!(l.abs_diff(-r) <= 1);
                let (s, c) = libm::sincos(target * f64::from(n));
                wave[0] += f64::from(l) * s;
                wave[1] += f64::from(l) * c;
                n += 1;
            }
        }
        let amplitude = 2. * libm::hypot(wave[0], wave[1]) / f64::from(n);
        assert!(
            (9500.0..10_500.0).contains(&amplitude),
            "{tempo}x, {shift} st, {amplitude}"
        );
    }
}

#[test]
fn alternating_extreme_steps_preserve_partial_reads() {
    let mut work = Workspace::new();
    let mut fft = Software::new();
    let mut whole = PhaseVocoder::new();
    let mut split = PhaseVocoder::new();
    let mut cursor = 0_u64;
    let mut audible = 0;
    for turn in 0..28 {
        let (unity, shift) = if turn % 2 == 0 {
            (65_510, -2)
        } else {
            (71_332, 2)
        };
        let rates = Rates::from_q16(unity, unity, shift).expect("extreme step");
        let input = Input {
            pcm: &[[9_000, -1_000]; INPUT_FRAMES],
            frame: u32::try_from(cursor >> 16).expect("short track"),
            fraction: u16::try_from(cursor & 65535).expect("fraction"),
            rates,
        };
        cursor += u64::from(rates.source_step()) * u64::try_from(HOP).expect("hop");
        let ready = whole.process(&mut work, &mut fft, input).expect("FFT");
        assert_eq!(split.process(&mut work, &mut fft, input), Ok(ready));
        if ready {
            audible += 1;
            let mut expected = [[0; 2]; HOP];
            let mut actual = [[0; 2]; HOP];
            assert_eq!(whole.render(&mut expected), HOP);
            for block in actual.chunks_mut(37) {
                assert_eq!(split.render(block), block.len());
            }
            assert_eq!(expected, actual);
        }
    }
    assert_eq!(audible, 24);
}

#[test]
fn phase_math_is_independent_of_the_fft_and_wrong_sizes_drop_pending_output() {
    use core::sync::atomic::{AtomicBool, Ordering};

    // Override only the rotation. The analysis and synthesis still use
    // the same software plan, passed through a trait object here.
    static ROTATED: AtomicBool = AtomicBool::new(false);
    struct Observed;
    impl PhaseMath for Observed {
        fn sin_cos_pi(phase: f32) -> (f32, f32) {
            ROTATED.store(true, Ordering::Relaxed);
            Libm::sin_cos_pi(phase)
        }
    }

    let mut work = Workspace::new();
    let mut stream = PhaseVocoder::new();
    let mut software = Software::new();
    let fft: &mut dyn PackedRealFft<Error = TransformError> = &mut software;
    let mut input = Input {
        pcm: &[[1_000, -2_000]; INPUT_FRAMES],
        frame: 0,
        fraction: 0,
        rates: Rates::new(1., 0).expect("unity"),
    };
    for _ in 0..5 {
        stream
            .process_with_math::<Observed, _>(&mut work, fft, input, |_| {})
            .expect("matching plan");
        input.frame += u32::try_from(HOP).expect("hop");
    }
    assert!(ROTATED.load(Ordering::Relaxed));
    assert!(stream.ready());

    // Reject a different plan before it can publish a partial spectrum.
    // The previous hop must no longer be available to the renderer.
    let mut roots = [Complex32::default(); 4];
    let plan = RealFft::new(8, &mut roots).expect("eight samples");
    let mut wrong = PackedRealPlan::new(plan, &mut []).expect("no scratch");
    assert_eq!(
        stream.process(&mut work, &mut wrong, input),
        Err(TransformError::LengthMismatch)
    );
    assert!(!stream.ready());
    assert_eq!(stream.render(&mut [[0; 2]; HOP]), 0);
}

#[test]
fn failed_synthesis_then_seek_cannot_replay_old_samples() {
    struct FailInverse(Software);
    impl PackedRealFft for FailInverse {
        type Error = &'static str;

        fn bins_len(&self) -> usize {
            BINS
        }

        fn forward_packed(&mut self, bins: &mut [Complex32]) -> Result<(), Self::Error> {
            self.0.forward_packed(bins).map_err(|_| "analysis")
        }

        fn inverse_packed(&mut self, _: &mut [Complex32]) -> Result<(), Self::Error> {
            Err("synthesis")
        }
    }
    let mut work = Workspace::new();
    let mut fft = Software::new();
    let mut stream = PhaseVocoder::new();
    let hop = u32::try_from(HOP).expect("hop");
    let mut input = Input {
        pcm: &[[2_000; 2]; INPUT_FRAMES],
        frame: 0,
        fraction: 0,
        rates: Rates::new(1., 0).expect("unity"),
    };
    for i in 0..5 {
        assert_eq!(stream.process(&mut work, &mut fft, input), Ok(i == 4));
        input.frame += hop;
    }
    // Abandon most of a ready hop. A fault must also invalidate the
    // partially modified phase history from the failed inverse.
    assert_eq!(stream.render(&mut [[0; 2]; 1]), 1);
    let mut failing = FailInverse(Software::new());
    assert_eq!(
        stream.process(&mut work, &mut failing, input),
        Err("synthesis")
    );
    let mut out = [[1; 2]; HOP];
    assert_eq!(stream.render(&mut out), 0);
    input.pcm = &[[0; 2]; INPUT_FRAMES];
    for i in 0..5 {
        assert_eq!(stream.process(&mut work, &mut fft, input), Ok(i == 4));
        input.frame += hop;
    }
    assert_eq!(stream.render(&mut out), HOP);
    assert_eq!(out, [[0; 2]; HOP]);
    input.frame = u32::MAX;
    assert_eq!(stream.process(&mut work, &mut fft, input), Ok(false));
    assert_eq!(stream.render(&mut out), 0);
}
