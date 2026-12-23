//! Compare the instrument's control wiring with direct subtractive dispatch.

use wavegraph_core::{Event, Process, ProcessContext, sample::I24};
use wavegraph_monosynth::{
    Adsr, FilterEnvelopeSource, Message, Monosynth, PwmRate, Tuning, Waveform,
};
use wavegraph_voices::SubtractiveVoice;

#[test]
fn every_control_reaches_the_voice_on_its_frame() {
    let tuning = Tuning::new(24_000_000, 544).expect("FM-1 clock");
    let mut synth = Monosynth::new(&tuning).with_idle_suspension();
    let mut direct = SubtractiveVoice::new(&tuning).with_idle_suspension();
    let at = |frame, message| Event {
        frame,
        port: 0,
        message,
    };
    let on = |note, velocity| Message::NoteOn { note, velocity };

    let render = |voice: &mut dyn Process<Message, I24>, events: &[Event<Message>]| {
        let mut samples = [I24::MAX; 128];
        voice.process(&mut ProcessContext {
            frames: samples.len(),
            inputs: &[],
            outputs: &mut [&mut samples],
            events,
            emit: &mut Err,
        });
        samples
    };

    // Give the two ADSRs and the two percentage controls distinct values.
    // Swapping two receivers with the same Rust payload must change the sound.
    let amp = Adsr {
        attack_us: 500,
        release_us: 750,
        ..Adsr::GATE
    };
    let filter = Adsr {
        attack_us: 3_000,
        ..Adsr::GATE
    };
    let start = [
        at(0, Message::Waveform(Waveform::Square)),
        at(0, Message::OscillatorShape(91)),
        at(0, Message::PwmRate(PwmRate::from_tenths_hz(320))),
        at(0, Message::VcaEnvelope(amp)),
        at(0, Message::FilterEnvelope(filter)),
        at(7, on(69, 119)),
        at(31, Message::CutoffHz(410)),
        at(32, Message::FilterEnvelopeDepth(17)),
        at(
            63,
            Message::FilterEnvelopeSource(FilterEnvelopeSource::Filter),
        ),
        at(127, on(76, 90)),
    ];
    let first = render(&mut synth, &start);
    assert_eq!(first, render(&mut direct, &start));
    assert!(first[7..].iter().any(|&s| s != I24::SILENCE));

    // A stale release cannot close the new key. The zero-velocity strike
    // and restrike on the same frame must leave the gate open, in that order.
    let next = [
        at(0, Message::NoteOff(69)),
        at(13, on(76, 0)),
        at(13, on(76, 111)),
        at(69, Message::NoteOff(76)),
    ];
    let second = render(&mut synth, &next);
    assert_eq!(second, render(&mut direct, &next));
    assert!(second[110..].iter().all(|&s| s == I24::SILENCE));
}
