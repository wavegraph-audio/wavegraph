//! Compare a one-slot bank's steals and live edits with a hand-played voice.

use wavegraph_core::{Event, Process, ProcessContext, sample::I24};
use wavegraph_polysynth::{
    Adsr, FilterEnvelopeSource, Message, Polysynth, PwmRate, Tuning, Waveform,
};
use wavegraph_voices::SubtractiveVoice;

#[test]
fn a_stolen_voice_restarts_both_contours_at_the_edit_frame() {
    let tuning = Tuning::new(48_000, 1).expect("audio clock");
    let mut bank = Polysynth::<1>::new(&tuning);
    let mut direct = SubtractiveVoice::new(&tuning);
    let on = |note, velocity| Message::NoteOn { note, velocity };
    let at = |frame, message| Event {
        frame,
        port: 0,
        message,
    };
    let mut render = |out: &mut [I24], events: &[Event<Message>]| {
        bank.process(&mut ProcessContext {
            frames: out.len(),
            inputs: &[],
            outputs: &mut [out],
            events,
            emit: &mut Err,
        });
    };

    // A zero-frame call programs the idle slot before the first strike.
    let setup = [
        Message::Waveform(Waveform::Square),
        Message::OscillatorShape(85),
        Message::PwmRate(PwmRate::from_tenths_hz(160)),
        Message::FilterEnvelopeSource(FilterEnvelopeSource::Filter),
        Message::FilterEnvelopeDepth(23),
        Message::FilterEnvelope(Adsr {
            attack_us: 2_000,
            ..Adsr::GATE
        }),
        Message::VcaEnvelope(Adsr {
            attack_us: 750,
            ..Adsr::GATE
        }),
        Message::CutoffHz(410),
        on(64, 98),
    ];
    render(&mut [], &setup.map(|message| at(0, message)));
    for message in setup {
        direct.apply(message);
    }

    // Change the cutoff and steal the slot at the same frame. The edit
    // must survive reassignment, and lifting the old key must be harmless.
    let cutoff = Message::CutoffHz(1_900);
    let mut actual = [I24::MAX; 128];
    render(
        &mut actual,
        &[
            at(31, cutoff),
            at(31, on(76, 113)),
            at(31, Message::NoteOff(64)),
            at(104, on(76, 0)),
        ],
    );

    // A bare voice would play legato. Lower its gate explicitly before
    // the new strike to reproduce the bank's retrigger policy. The amp
    // releases immediately at frame 104, so the remaining samples are zero.
    let mut expected = [I24::SILENCE; 128];
    assert!(direct.render_if_active(&mut expected[..31]));
    direct.apply(cutoff);
    direct.apply(Message::NoteOff(64));
    direct.apply(on(76, 113));
    assert!(direct.render_if_active(&mut expected[31..104]));
    assert_eq!(actual, expected);
}
