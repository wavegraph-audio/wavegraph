//! Exercise the same optional rack definition as a desktop host.
#![cfg(feature = "catalog")]

use wavegraph_core::{Event, ProcessContext, midi::MidiMessage};
use wavegraph_instrument::{Instrument, Message, Snapshot};
use wavegraph_wavetable::{DESCRIPTORS, INSTRUMENT, PRESETS, parameter};

fn apply(voice: &mut dyn Instrument, message: Message) {
    voice.process(&mut ProcessContext {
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
}

#[test]
fn factory_sounds_round_trip_with_live_scan_edits() {
    let mut voice = (INSTRUMENT.create)(44_100, &[]).expect("rack");
    let mut state = Snapshot::default();
    let mut restored = Snapshot::default();
    voice.capture(&mut state);
    let initial = state.clone();
    for (index, preset) in PRESETS.iter().enumerate() {
        assert_eq!((INSTRUMENT.preset)(index), Some(preset.name));
        apply(&mut *voice, Message::Preset(index));
        voice.capture(&mut state);
        if index == 0 {
            assert_eq!(state, initial);
        }
        for d in DESCRIPTORS {
            assert_eq!(state.value(d.id), preset.scan.value(d.id));
        }
        apply(&mut *voice, Message::Midi(MidiMessage::Control(16, 96)));
        voice.capture(&mut state);
        assert_eq!(state.value(parameter::START), Some(96.));
        let bytes = state.save();
        let mut other = (INSTRUMENT.create)(44_100, &[]).expect("second rack");
        assert!(other.restore(&bytes[..3]).is_err());
        other.capture(&mut restored);
        assert_eq!(initial, restored);
        other.restore(&bytes).expect("restore");
        other.capture(&mut restored);
        assert_eq!(state, restored);
    }
    assert!((INSTRUMENT.preset)(PRESETS.len()).is_none());
}

#[test]
fn desktop_dials_and_midi_map_to_the_same_native_settings() {
    INSTRUMENT.validate_descriptors().expect("scan controls");
    for (dial, d) in INSTRUMENT.parameters.iter().zip(DESCRIPTORS) {
        for cc in 0..=127 {
            let setting = dial.setting(f32::from(cc));
            assert_eq!(setting.id, d.id);
            assert_eq!(setting.value, (d.from_midi)(cc));
            assert!((INSTRUMENT.accepts)(setting));
        }
    }
}
