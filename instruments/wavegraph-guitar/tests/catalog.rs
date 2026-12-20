//! Exercise the public catalog adapter with the same input as a rack.
#![cfg(feature = "catalog")]

use wavegraph_core::sample::I24;
use wavegraph_core::{Event, ProcessContext, midi::MidiMessage, parameter::ParameterOwner};
use wavegraph_guitar::{
    INSTRUMENT,
    parameter::{DEPTH, RISE},
};
use wavegraph_instrument::{Instrument, Message, Setting, Snapshot};

fn edit(voice: &mut dyn Instrument, message: Message) -> Snapshot {
    voice.process(&mut ProcessContext {
        frames: 0,
        inputs: &[],
        outputs: &mut [&mut [I24::SILENCE; 0]],
        events: &[Event {
            frame: 0,
            port: 0,
            message,
        }],
        emit: &mut Err,
    });
    let mut state = Snapshot::default();
    voice.capture(&mut state);
    state
}

#[test]
fn all_cc_positions_panel_endpoints_and_native_values_agree() {
    INSTRUMENT.validate_descriptors().expect("unique controls");
    let mut voice = INSTRUMENT.instantiate(44_100, &[]).expect("valid voice");
    for (d, control) in INSTRUMENT.descriptors.iter().zip(INSTRUMENT.parameters) {
        assert_eq!(d.id, control.id);
        for (p, expected) in [(0., d.min), (127., d.max)] {
            assert_eq!(control.setting(p).value, expected);
        }
        for v in 0..=127 {
            let expected = (d.from_midi)(v);
            let m = Message::Midi(MidiMessage::Control(d.ccs[0], v));
            let observed = edit(voice.as_mut(), m);
            assert_eq!(observed.value(d.id), Some(expected));
            assert_eq!(control.setting(f32::from(v)).value, expected);
            assert_eq!(
                control.setting((control.position)(expected)).value,
                expected
            );
        }
        for value in [f32::INFINITY, f32::NAN, d.max + 1., d.min - 1., 0.5] {
            assert!(!(INSTRUMENT.accepts)(Setting { id: d.id, value }));
        }
    }
}

#[test]
fn snapshots_preserve_the_program_and_release_clip_ownership() {
    let mut rack = INSTRUMENT
        .instantiate(48_000, &[("rise".into(), "93".into())])
        .expect("options");
    let voice = rack.as_mut();
    let original = edit(voice, Message::ClipControl(16, 127));
    let state = original.state(DEPTH).expect("depth");
    assert_eq!(state.owner, ParameterOwner::Clip);
    assert_eq!((state.base, state.effective), (0., 12.));
    assert_eq!(original.value(RISE), Some(93.));

    // Echoing a displayed value must leave the next clip event in charge.
    let _ = edit(
        voice,
        Message::Set(Setting {
            id: DEPTH,
            value: 12.,
        }),
    );
    assert_eq!(
        edit(voice, Message::ClipControl(16, 0)).value(DEPTH),
        Some(-12.)
    );
    let _ = edit(
        voice,
        Message::Set(Setting {
            id: DEPTH,
            value: -3.,
        }),
    );
    let manual = edit(voice, Message::ClipControl(16, 127));
    assert_eq!(manual.value(DEPTH), Some(-3.));
    assert_eq!(
        manual.state(DEPTH).expect("manual").owner,
        ParameterOwner::Manual
    );
    let _ = edit(voice, Message::EndClip);
    assert_eq!(
        edit(voice, Message::ClipControl(16, 127)).value(DEPTH),
        Some(12.)
    );
    assert_eq!(edit(voice, Message::EndClip).value(DEPTH), Some(-3.));

    let bytes = original.save();
    let mut truncated = bytes.clone();
    truncated.pop();
    assert!(voice.restore(&truncated).is_err());
    assert_eq!(edit(voice, Message::Reset).value(DEPTH), Some(-3.));
    voice.restore(&bytes).expect("valid saved program");
    let restored = edit(voice, Message::Reset);
    assert_eq!(restored.value(DEPTH), Some(0.));
    assert_eq!(restored.value(RISE), Some(93.));
    assert_eq!(restored.save(), bytes);
    assert!(
        INSTRUMENT
            .instantiate(48_000, &[("rise".into(), "0".into())])
            .is_err()
    );
    assert!(
        INSTRUMENT
            .instantiate(48_000, &[("missing".into(), "1".into())])
            .is_err()
    );
}
