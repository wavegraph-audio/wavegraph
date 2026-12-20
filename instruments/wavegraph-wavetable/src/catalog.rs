//! A rack owns the tuning table and selects one factory program per instance.
extern crate alloc;
use crate::{
    DESCRIPTORS, FACTORY_BANKS, Message, PRESETS, Scan, Tuning, Voice, Wavetable, parameter,
};
use alloc::{boxed::Box, string::String, vec::Vec};
use wavegraph_core::sample::I24;
use wavegraph_core::{Port, Process, ProcessContext, midi::MidiMessage};
use wavegraph_instrument::{
    self as catalog, Control, DialPanel, Instrument, InstrumentDefinition, Message as Input, Notes,
    Setting, Snapshot, Sound, nearest_integer,
};
use wavegraph_ui::Colorable;

const CONTROLS: &[Control] = &[
    Control::new(&DESCRIPTORS[0], |v| v, nearest_integer),
    Control::new(&DESCRIPTORS[1], |v| v, nearest_integer),
    Control::new(&DESCRIPTORS[2], parameter::time_position, parameter::time),
    Control::new(&DESCRIPTORS[3], |v| v * 127. / 4., parameter::mode),
];

/// Register the four factory programs as the WGL kind `wavetable`.
pub static INSTRUMENT: InstrumentDefinition = InstrumentDefinition {
    kind: "wavetable",
    name: "Wavetable",
    inputs: &[],
    outputs: &["out"],
    notes: Notes::Pitched,
    parameters: CONTROLS,
    descriptors: DESCRIPTORS,
    faceplate: &DialPanel {
        title: "WAVETABLE",
        colors: Wavetable::COLOR_SCHEME,
        columns: 2,
        controls: CONTROLS,
    },
    preset: |i| PRESETS.get(i).map(|p| p.name),
    accepts: |s| {
        DESCRIPTORS
            .iter()
            .any(|d| d.id == s.id && d.accepts(s.value))
    },
    create: |rate, options| {
        let tuning = Tuning::new(rate, 1).ok_or("invalid wavetable clock")?;
        let voice = Wavetable::with_tuning(tuning, &FACTORY_BANKS).ok_or("empty factory bank")?;
        let mut rack = Rack {
            voice,
            patch: Patch {
                bank: 0,
                scan: PRESETS[0].scan,
            },
        };
        rack.recall(0);
        for (key, text) in options {
            let d = DESCRIPTORS
                .iter()
                .find(|d| d.key == key)
                .ok_or_else(|| alloc::format!("unknown wavetable option {key}"))?;
            let value = catalog::option::<f32>(key, text, d.min..=d.max)?;
            if !rack.patch.scan.set(d.id, value) {
                return Err(alloc::format!("invalid wavetable {key}"));
            }
        }
        rack.voice.scan(rack.patch.scan);
        Ok(Box::new(rack))
    },
};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Patch {
    bank: u8,
    scan: Scan,
}

// Stored with the sound, outside the MIDI control range. Live program
// changes use Input::Preset and recall a complete set of defaults.
const PROGRAM_ID: u16 = u16::MAX;

impl Sound for Patch {
    fn value(&self, id: u16) -> Option<f32> {
        self.scan.value(id)
    }

    fn save(&self) -> Vec<u8> {
        let program = Setting {
            id: PROGRAM_ID,
            value: f32::from(self.bank),
        };
        let scan = DESCRIPTORS.iter().map(|d| Setting {
            id: d.id,
            value: self.value(d.id).expect("scan control"),
        });
        catalog::save_settings(core::iter::once(program).chain(scan))
    }
}

struct Rack {
    voice: Wavetable<'static, Tuning>,
    patch: Patch,
}

impl Rack {
    fn silence(&mut self) {
        self.voice.keyboard.clear();
        self.voice.voices.slots_mut().fill(Voice::idle());
    }

    fn recall(&mut self, index: usize) {
        let Some(preset) = PRESETS.get(index) else {
            return;
        };
        // A new transpose changes the note-off mapping. Retire the previous
        // pitches before applying it, including any notes in release.
        self.silence();
        let bank = u8::try_from(index).expect("factory bank");
        self.patch = Patch {
            bank,
            scan: preset.scan,
        };
        self.voice.apply(Message::Bank(bank));
        self.voice.apply(Message::Scan(preset.scan));
        self.voice.apply(Message::Envelope(preset.envelope));
        self.voice.apply(Message::VoiceMode(preset.mode));
    }

    fn input(&mut self, input: Input) {
        let transpose = PRESETS[usize::from(self.patch.bank)].transpose;
        let pitch = |note: u8| note.saturating_add_signed(transpose).min(127);
        let setting = match input {
            Input::Midi(MidiMessage::On(n)) | Input::Slide(n) => {
                return self.voice.apply(Message::NoteOn {
                    note: pitch(n.number),
                    velocity: n.velocity,
                });
            }
            Input::Midi(MidiMessage::Off(n)) => {
                return self.voice.apply(Message::NoteOff(pitch(n)));
            }
            Input::Midi(MidiMessage::Control(120, _)) | Input::Reset => return self.silence(),
            Input::Midi(MidiMessage::Control(123, _)) => {
                self.voice.keyboard.clear();
                for v in self.voice.voices.slots_mut() {
                    v.release(&self.voice.timing, &self.voice.position_timing);
                }
                return;
            }
            Input::Midi(MidiMessage::Control(cc, value)) | Input::ClipControl(cc, value) => {
                let Some(d) = DESCRIPTORS.iter().find(|d| d.ccs.contains(&cc)) else {
                    return;
                };
                Setting {
                    id: d.id,
                    value: (d.from_midi)(value),
                }
            }
            Input::Set(s) => s,
            Input::Preset(index) => return self.recall(index),
            Input::EndClip => return,
        };
        if self.patch.scan.set(setting.id, setting.value) {
            self.voice.scan(self.patch.scan);
        }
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
        catalog::render_events(self, cx, Self::input, |rack, outputs, range| {
            rack.voice.render(&mut outputs[0][range]);
        });
    }
}

impl Instrument for Rack {
    fn capture(&self, target: &mut Snapshot) {
        target.store(self.patch)
    }

    fn restore(&mut self, sound: &[u8]) -> Result<(), String> {
        // Validate the whole sound before changing the playing instance.
        // Records can arrive in any order. Recall first, then apply edits.
        let settings =
            catalog::load_settings(sound, |s| s.id == PROGRAM_ID || (INSTRUMENT.accepts)(s))?;
        let program = settings
            .iter()
            .find(|s| s.id == PROGRAM_ID)
            .ok_or("missing bank")?;
        let (bank, preset) = (0_u8..)
            .zip(PRESETS)
            .find(|(i, _)| f32::from(*i) == program.value)
            .ok_or("invalid bank")?;
        let mut scan = preset.scan;
        for s in settings.into_iter().filter(|s| s.id != PROGRAM_ID) {
            scan.set(s.id, s.value);
        }
        self.recall(usize::from(bank));
        self.patch.scan = scan;
        self.voice.scan(scan);
        Ok(())
    }
}
