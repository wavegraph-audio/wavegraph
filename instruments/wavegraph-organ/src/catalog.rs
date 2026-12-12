//! The organ's statically linkable rack definition.
extern crate alloc;
use crate::{
    Message, Organ, Params,
    parameter::{self, DECAY, DESCRIPTORS, PERCUSSION, RELEASE, TONE},
};
use alloc::{boxed::Box, string::String, vec::Vec};
use core::ops::Range;
use wavegraph_core::{Port, Process, ProcessContext, midi::MidiMessage};
use wavegraph_instrument::{
    self as catalog, Control, DialPanel, Instrument, InstrumentDefinition, Message as Input, Notes,
    Setting, Snapshot, Sound, nearest_integer as nearest,
};
use wavegraph_sample::I24;
use wavegraph_ui::Colorable;

fn native(s: Setting) -> Option<Message> {
    Message::from_native(s.id, s.value)
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Panel motion and native ranges are finite and bounded."
)]
const CONTROLS: &[Control] = &[
    Control::new(&DESCRIPTORS[0], |v| v, nearest),
    Control::new(&DESCRIPTORS[1], |v| v, nearest),
    Control::new(
        &DESCRIPTORS[2],
        |v| (v - 5.) * 127. / 495.,
        parameter::decay,
    ),
    Control::new(&DESCRIPTORS[3], |v| v * 127. / 1000., parameter::release),
    Control::new(&DESCRIPTORS[4], |v| v * 127., parameter::voicing),
];

/// Register the four-voice house organ with a rack application.
pub static INSTRUMENT: InstrumentDefinition = InstrumentDefinition {
    kind: "organ",
    name: "M1 House Organ",
    inputs: &[],
    outputs: &["out"],
    notes: Notes::Pitched,
    parameters: CONTROLS,
    descriptors: DESCRIPTORS,
    faceplate: &DialPanel {
        title: "M1 HOUSE ORGAN",
        colors: Organ::COLOR_SCHEME,
        columns: 3,
        controls: CONTROLS,
    },
    preset: |_| None,
    accepts: |s| native(s).is_some(),
    create: |rate, options| {
        let mut organ = Organ::new(rate, 1).ok_or("invalid organ sample rate")?;
        for (key, value) in options {
            let id = match key.as_str() {
                "tone" => TONE,
                "percussion" => PERCUSSION,
                "release" => RELEASE,
                "decay" => DECAY,
                _ => return Err(alloc::format!("unknown organ option {key}")),
            };
            let v = value
                .parse::<f32>()
                .map_err(|_| alloc::format!("invalid {key}"))?;
            organ.apply(
                native(Setting { id, value: v }).ok_or_else(|| alloc::format!("invalid {key}"))?,
            );
        }
        Ok(Box::new(organ))
    },
};

impl Sound for Params {
    fn value(&self, id: u16) -> Option<f32> {
        self.native_value(id)
    }
    fn save(&self) -> Vec<u8> {
        catalog::save_settings(CONTROLS.iter().filter_map(|c| {
            Some(Setting {
                id: c.id,
                value: self.value(c.id)?,
            })
        }))
    }
}
impl Organ {
    fn catalog_input(&mut self, m: Input) {
        let message = match m {
            Input::Midi(MidiMessage::On(n)) | Input::Slide(n) => Message::NoteOn {
                note: n.number,
                velocity: n.velocity,
            },
            Input::Midi(MidiMessage::Off(n)) => Message::NoteOff(n),
            Input::Midi(MidiMessage::Control(120, _)) | Input::Reset => Message::Reset,
            Input::Midi(MidiMessage::Control(123, _)) => Message::AllNotesOff,
            Input::Set(s) => {
                let Some(m) = native(s) else { return };
                m
            }
            Input::Midi(MidiMessage::Control(cc, v)) | Input::ClipControl(cc, v) => {
                let Some(d) = DESCRIPTORS.iter().find(|d| d.ccs.contains(&cc)) else {
                    return;
                };
                let Some(m) = Message::from_native(d.id, (d.from_midi)(v)) else {
                    return;
                };
                m
            }
            Input::EndClip | Input::Preset(_) => return,
        };
        self.apply(message);
    }
    fn catalog_render(&mut self, outputs: &mut [&mut [I24]], range: Range<usize>) {
        self.render(&mut outputs[0][range]);
    }
}
impl Process<Input, I24> for Organ {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Input, I24>) {
        catalog::render_events(self, cx, Self::catalog_input, Self::catalog_render);
    }
}
impl Instrument for Organ {
    fn capture(&self, target: &mut Snapshot) {
        target.store(self.params())
    }
    fn restore(&mut self, sound: &[u8]) -> Result<(), String> {
        for s in catalog::load_settings(sound, INSTRUMENT.accepts)? {
            self.catalog_input(Input::Set(s));
        }
        Ok(())
    }
}

#[test]
fn panel_and_midi_edits_agree_with_the_published_scale() {
    INSTRUMENT.validate_descriptors().expect("organ controls");
    let mut organ = Organ::new(44_100, 1).expect("sample rate");
    for (control, d) in CONTROLS.iter().zip(DESCRIPTORS) {
        for v in 0..=127 {
            let expected = (d.from_midi)(v);
            assert_eq!(control.setting(f32::from(v)).value, expected);
            organ.catalog_input(Input::Midi(MidiMessage::Control(d.ccs[0], v)));
            assert_eq!(organ.params().native_value(d.id), Some(expected));
        }
    }
}
