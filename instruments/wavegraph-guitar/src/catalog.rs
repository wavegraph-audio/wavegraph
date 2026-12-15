//! Rack adapter. Clip automation temporarily overrides the edited program.
//! A live edit takes over its dial until the clip ends.
extern crate alloc;
use crate::{DESCRIPTORS, Guitar, Message, PRESETS, Params, parameter};
use alloc::{boxed::Box, string::String, vec::Vec};
use core::ops::Range;
use wavegraph_core::{
    Port, Preset, Process, ProcessContext,
    midi::MidiMessage,
    parameter::{ManualPolicy, ParameterOwnership, State},
};
use wavegraph_instrument::{
    self as catalog, Control, DialPanel, Instrument, InstrumentDefinition, Message as Input, Notes,
    Setting, Snapshot, Sound,
};
use wavegraph_sample::I24;
use wavegraph_ui::Colorable;

// Invert the parameter scales before rounding at the receiving dial.
// A fine drag can land between the 128 discrete MIDI positions.
const CONTROLS: &[Control] = &[
    Control::new(
        &DESCRIPTORS[0],
        |v| (v + 12.) * 127. / 24.,
        parameter::depth,
    ),
    Control::new(&DESCRIPTORS[1], |v| v * 127. / 1000., parameter::time),
    Control::new(&DESCRIPTORS[2], |v| (v - 1.) * 127. / 999., parameter::ramp),
    Control::new(&DESCRIPTORS[3], |v| v * 127. / 1000., parameter::time),
    Control::new(&DESCRIPTORS[4], |v| (v - 1.) * 127. / 999., parameter::ramp),
    Control::new(&DESCRIPTORS[5], |v| v * 127., parameter::tone),
];

/// Link this definition into a rack to make the WGL kind `guitar` available.
pub static INSTRUMENT: InstrumentDefinition = InstrumentDefinition {
    kind: "guitar",
    name: "Glass Guitar",
    inputs: &[],
    outputs: &["out"],
    notes: Notes::Pitched,
    parameters: CONTROLS,
    descriptors: DESCRIPTORS,
    faceplate: &DialPanel {
        title: "GLASS GUITAR",
        colors: Guitar::COLOR_SCHEME,
        columns: 3,
        controls: CONTROLS,
    },
    preset: |i| PRESETS.get(i).map(Preset::name),
    accepts: |s| {
        DESCRIPTORS
            .iter()
            .any(|d| d.id == s.id && d.accepts(s.value))
    },
    create: |rate, options| {
        let mut guitar = Guitar::new(rate).ok_or("invalid guitar sample rate")?;
        for (key, text) in options {
            let d = DESCRIPTORS
                .iter()
                .find(|d| d.key == key)
                .ok_or_else(|| alloc::format!("unknown guitar option {key}"))?;
            let value = catalog::option::<f32>(key, text, d.min..=d.max)?;
            if !guitar.params.set(d.id, value) {
                return Err(alloc::format!("invalid guitar {key}"));
            }
        }
        Ok(Box::new(Rack {
            sound: Performance::new(guitar.params()),
            guitar,
            clip_wheel: false,
        }))
    },
};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Performance {
    base: Params,
    owners: ParameterOwnership<{ DESCRIPTORS.len() }>,
}

impl Performance {
    fn new(base: Params) -> Self {
        Self {
            base,
            owners: ParameterOwnership::new(),
        }
    }

    fn edit(&mut self, s: Setting) {
        if let Some(i) = DESCRIPTORS.iter().position(|d| d.id == s.id)
            && self.value(s.id) != Some(s.value)
            && self.base.set(s.id, s.value)
        {
            self.owners.manual(i, ManualPolicy::TakeOver);
        }
    }

    fn effective(&self) -> Params {
        let mut params = self.base;
        for (i, d) in DESCRIPTORS.iter().enumerate() {
            if let Some(v) = self.owners.automated(i) {
                params.set(d.id, (d.from_midi)(v));
            }
        }
        params
    }
}

impl Sound for Performance {
    fn value(&self, id: u16) -> Option<f32> {
        self.effective().native_value(id)
    }
    fn state(&self, id: u16) -> Option<State> {
        let i = DESCRIPTORS.iter().position(|d| d.id == id)?;
        Some(State {
            base: self.base.native_value(id)?,
            effective: self.value(id)?,
            owner: self.owners.owner(i),
        })
    }
    fn save(&self) -> Vec<u8> {
        catalog::save_settings(DESCRIPTORS.iter().filter_map(|d| {
            Some(Setting {
                id: d.id,
                value: self.base.native_value(d.id)?,
            })
        }))
    }
}

struct Rack {
    guitar: Guitar,
    sound: Performance,
    clip_wheel: bool,
}

impl Rack {
    fn input(&mut self, input: Input) {
        use MidiMessage::{Control as C, Off, On};
        match input {
            Input::Midi(On(n)) | Input::Slide(n) => {
                return self.guitar.apply(Message::NoteOn {
                    note: n.number,
                    velocity: n.velocity,
                });
            }
            Input::Midi(Off(n)) => return self.guitar.apply(Message::NoteOff(n)),
            Input::Midi(C(1, v)) | Input::ClipControl(1, v) => {
                self.clip_wheel = matches!(input, Input::ClipControl(..));
                return self.guitar.apply(Message::Control(1, v));
            }
            Input::Midi(C(cc @ (120 | 123), v)) => {
                return self.guitar.apply(Message::Control(cc, v));
            }
            Input::Midi(C(cc, v)) | Input::ClipControl(cc, v) => {
                let Some(i) = DESCRIPTORS.iter().position(|d| d.ccs.contains(&cc)) else {
                    return;
                };
                let d = &DESCRIPTORS[i];
                if matches!(input, Input::Midi(_)) {
                    self.sound.edit(Setting {
                        id: d.id,
                        value: (d.from_midi)(v),
                    });
                } else {
                    self.sound.owners.automate(i, v);
                }
            }
            Input::Set(s) => self.sound.edit(s),
            Input::Preset(i) => {
                let Some(preset) = PRESETS.get(i) else { return };
                self.sound.base = preset.params;
            }
            Input::Reset | Input::EndClip => {
                self.sound = Performance::new(self.sound.base);
                if input == Input::Reset {
                    self.guitar.apply(Message::Reset);
                } else if self.clip_wheel {
                    self.guitar.apply(Message::Control(1, 0));
                }
                self.clip_wheel = false;
            }
        }
        self.guitar.apply(Message::Program(self.sound.effective()));
    }

    fn render(&mut self, outputs: &mut [&mut [I24]], range: Range<usize>) {
        self.guitar.render(&mut outputs[0][range]);
    }
}

impl Process<Input, I24> for Rack {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Input, I24>) {
        catalog::render_events(self, cx, Self::input, Self::render);
    }
}

impl Instrument for Rack {
    fn capture(&self, target: &mut Snapshot) {
        target.store(self.sound)
    }
    fn restore(&mut self, sound: &[u8]) -> Result<(), String> {
        let mut params = self.sound.base;
        for s in catalog::load_settings(sound, INSTRUMENT.accepts)? {
            params.set(s.id, s.value);
        }
        self.sound = Performance::new(params);
        self.guitar.apply(Message::Program(params));
        Ok(())
    }
}
