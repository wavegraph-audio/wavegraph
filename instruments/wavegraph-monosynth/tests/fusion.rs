//! Compare split spans and typed events with one uninterrupted voice.

use wavegraph_core::{Event, Process, ProcessContext, sample::I24};
use wavegraph_monosynth::{
    Adsr,
    FilterEnvelopeSource::{Amp, Filter},
    Message, Monosynth, PwmRate, Tuning, Waveform,
};
use wavegraph_voices::SubtractiveVoice;

#[test]
fn the_fused_voice_keeps_both_clocks_and_both_contours_running() {
    let tuning = Tuning::new(2_048, 1).expect("exact binary sample period");
    let mut fused = Monosynth::new(&tuning).with_idle_suspension();
    let mut native = SubtractiveVoice::new(&tuning).with_idle_suspension();
    let on = |note, velocity| Message::NoteOn { note, velocity };
    let attack = |attack_us| Adsr {
        attack_us,
        ..Adsr::GATE
    };

    // Deliver each edit without consuming a frame. This leaves every sample
    // in the test to the same conditional path a mixer uses.
    let send = |voice: &mut Monosynth<'_>, reference: &mut SubtractiveVoice<'_>, message| {
        voice.process(&mut ProcessContext::<_, I24> {
            frames: 0,
            inputs: &[],
            outputs: &mut [&mut []],
            events: &[Event {
                frame: 0,
                port: 0,
                message,
            }],
            emit: &mut Err,
        });
        reference.apply(message);
    };
    for edit in [
        Message::Waveform(Waveform::Square),
        Message::OscillatorShape(100),
        Message::PwmRate(PwmRate::from_tenths_hz(320)),
    ] {
        send(&mut fused, &mut native, edit);
    }

    // Skip 16 frames. A4 advances 16 * 440 / 2048 = 3 + 7/16 cycles.
    // The 32 Hz triangle advances 1/4 cycle, moving the edge halfway
    // from 1/2 to 1/8 duty. The oscillator is now past that 5/16 edge.
    let mut rest = [I24::MAX; 16];
    assert!(!fused.render_if_active(&mut rest));
    assert_eq!(rest, [I24::MAX; 16]);
    assert!(!native.render_if_active(&mut rest));

    // The balancing low level is -floor(32767 * 5 / 11) = -14894.
    // With the filter open, velocity 7 scales it by 7/8 and the signed
    // shift rounds down to -13033. This checks both paths independently.
    send(&mut fused, &mut native, on(69, 7));
    let mut first = [I24::SILENCE];
    assert!(fused.render_if_active(&mut first));
    assert_eq!(first[0].inner(), -13_033);
    first.fill(I24::SILENCE);
    native.render(&mut first);
    assert_eq!(first[0].inner(), -13_033);

    // Switch sources while two unequal attacks are running. An unused
    // contour must keep advancing, and sharing the amp between filter
    // and VCA must never advance it twice.
    for edit in [
        Message::NoteOff(69),
        Message::CutoffHz(71),
        Message::FilterEnvelopeDepth(67),
        Message::VcaEnvelope(attack(180_000)),
        Message::FilterEnvelope(attack(310_000)),
        on(52, 113),
    ] {
        send(&mut fused, &mut native, edit);
    }
    // The split and uninterrupted paths now share a loop. Also compare
    // four points in each span with the handwritten renderer at 76472a72a,
    // so a timing error common to both paths cannot pass unnoticed.
    for (wave, source, checkpoints) in [
        (Waveform::Sine, Amp, [-1159, 28204, -38010, -39767]),
        (Waveform::Sawtooth, Filter, [-21031, -7478, -61313, -105370]),
        (Waveform::Triangle, Amp, [-67685, -179054, 92817, -76177]),
        (Waveform::Square, Filter, [-127597, 340613, -182522, 179620]),
    ] {
        send(&mut fused, &mut native, Message::Waveform(wave));
        send(
            &mut fused,
            &mut native,
            Message::FilterEnvelopeSource(source),
        );

        // Cross the mixer's 32-frame boundary from either side while
        // the reference renders one uninterrupted span.
        let mut expected = [I24::SILENCE; 129];
        native.render(&mut expected);
        let mut actual = [I24::MAX; 129];
        let mut remaining = &mut actual[..];
        for frames in [0, 1, 31, 32, 33, 32] {
            let (span, rest) = remaining.split_at_mut(frames);
            assert!(fused.render_if_active(span));
            remaining = rest;
        }
        assert_eq!(actual, expected, "{wave:?}, {source:?}");
        assert_eq!([0, 31, 64, 128].map(|i| actual[i].inner()), checkpoints);
    }
}
