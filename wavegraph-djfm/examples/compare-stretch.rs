//! Compare pitch and attack timing at desktop DJ's tempo limits.
//! Run `cargo run -p wavegraph-djfm --features key-lock --example compare-stretch`.
//! A single tone and a pulse measure pitch and onset timing. Listening
//! tests on music are still needed to assess mix quality.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Four seconds at 44.1 kHz. The Q16 transport fits in u64."
)]

use core::f64::consts::TAU;
use wavegraph_sampler::StereoStretcher;
use wavegraph_vocoder::{
    HOP, INPUT_FRAMES, Input, MARGIN, PhaseVocoder, Rates, Software, Workspace,
};

const RATE: u32 = 44_100;
const ATTACK: u32 = 2 * RATE;

fn main() {
    // Round the three-second observation down to whole synthesis hops.
    let length = 3 * usize::try_from(RATE).expect("one second") / HOP * HOP;
    // The vocoder reads MARGIN frames before its source clock. Give it
    // silence before frame zero and use that same zero for WSOLA.
    let mut source = vec![[0_i16; 2]; MARGIN];
    source.extend((0..4 * RATE).map(|n| {
        let phase = TAU * 440. * f64::from(n) / f64::from(RATE);
        #[allow(clippy::cast_possible_truncation, reason = "Peak amplitude is 6000.")]
        let tone = (6000. * phase.sin()).round() as i16;
        let pulse = if (ATTACK..ATTACK + 220).contains(&n) {
            20_000
        } else {
            0
        };
        [tone, pulse]
    }));
    let bytes: Vec<_> = source[MARGIN..]
        .iter()
        .map(|[l, r]| {
            let [a, b] = l.to_le_bytes();
            let [c, d] = r.to_le_bytes();
            [a, b, c, d]
        })
        .collect();

    for tempo in [0.92, 1.08] {
        let rates = Rates::new(tempo, 0).expect("supported tempo");
        let step = rates.source_step();
        // Each output frame consumes step / 65536 source frames. Keep the
        // fraction across calls even though WSOLA reads integer positions.
        let clock = |n: usize| u64::try_from(n).expect("output index") * u64::from(step);
        let due = f64::from(ATTACK) * 65536. / f64::from(step);
        println!("Tempo {tempo}x, target 440 Hz, pulse due at output frame {due:.1}");

        let mut wsola = StereoStretcher::new();
        let mut output = Vec::with_capacity(length);
        while output.len() < length {
            let frame = usize::try_from(clock(output.len()) >> 16).expect("source frame");
            let samples = wsola.render(frame, length - output.len(), None, |range| &bytes[range]);
            assert!(!samples.is_empty());
            output.extend_from_slice(samples);
        }
        report("WSOLA", &output, due);

        let mut vocoder = PhaseVocoder::new();
        let mut workspace = Workspace::new();
        let mut fft = Software::new();
        // Leave warm-up hops silent in place so the pulse retains its
        // absolute time. The pitch measurement skips the first 250 ms.
        output.fill([0; 2]);
        for (i, hop) in output.as_chunks_mut::<HOP>().0.iter_mut().enumerate() {
            let position = clock(i * HOP);
            let frame = u32::try_from(position >> 16).expect("source frame");
            let start = usize::try_from(frame).expect("source index");
            let input = Input {
                pcm: source[start..]
                    .first_chunk::<INPUT_FRAMES>()
                    .expect("window"),
                frame,
                fraction: u16::try_from(position & 65535).expect("Q16 fraction"),
                rates,
            };
            if vocoder
                .process(&mut workspace, &mut fft, input)
                .expect("software FFT")
            {
                assert_eq!(vocoder.render(hop), HOP);
            }
        }
        // At 44.1 kHz the onset detector should anchor this isolated
        // edge to the nearest sample, allowing one sample for rounding.
        let error = report("Vocoder", &output, due);
        assert!(error.abs() <= 1.);
    }
}

fn report(name: &str, audio: &[[i16; 2]], due: f64) -> f64 {
    // One rising crossing per cycle over one second gives hertz. Measure
    // the right channel's first half-height crossing relative to the clock.
    let second = usize::try_from(RATE).expect("one second");
    let hz = audio[second / 4..=second / 4 + second]
        .windows(2)
        .filter(|w| w[0][0] <= 0 && w[1][0] > 0)
        .count();
    let onset = audio
        .iter()
        .position(|pair| pair[1] >= 10_000)
        .expect("pulse");
    let error = f64::from(u32::try_from(onset).expect("output frame")) - due;
    println!("  {name:8} {hz} Hz, pulse error {error:+.1} frames");
    assert!(hz.abs_diff(440) <= 1);
    error
}
