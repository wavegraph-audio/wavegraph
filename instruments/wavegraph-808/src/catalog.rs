//! Track adapter for the analog kit, including its four timbre controls.
extern crate alloc;
use crate::{Controls, Message, Tr808, Voice};
use alloc::{boxed::Box, string::String, vec::Vec};
use core::ops::Range;
use wavegraph_core::sample::I24;
use wavegraph_core::{Port, Process, ProcessContext, midi::MidiMessage};
use wavegraph_instrument::{
    self as catalog, Control, DRUM_GAIN_CCS, DialPanel, Instrument, InstrumentDefinition,
    Message as Input, Notes, Setting, Snapshot, Sound,
};
use wavegraph_ui::Colorable;

const fn dial(index: usize) -> Control {
    Control::new(&crate::DESCRIPTORS[index], |v| v, catalog::nearest_integer)
}
/// The kit's four sound dials, in faceplate and saved-project order.
pub const TIMBRE_DIALS: [Control; 4] = [dial(0), dial(1), dial(2), dial(3)];
const CONTROLS: [Control; 10] = catalog::drum_controls(TIMBRE_DIALS, &Voice::LANES);

/// The 808's rack mix, dry kick, drum lanes, and sound controls.
pub static INSTRUMENT: InstrumentDefinition = InstrumentDefinition {
    kind: "tr808",
    name: "TR-808 Rhythm Composer",
    inputs: &[],
    outputs: &["out", "kick"],
    notes: Notes::Drums {
        lanes: &Voice::LANES,
        lane: |key| Voice::from_midi_note(key).map(|voice| voice as usize),
    },
    parameters: &CONTROLS,
    descriptors: crate::DESCRIPTORS,
    faceplate: &DialPanel {
        title: "TR-808 RHYTHM COMPOSER",
        colors: Tr808::COLOR_SCHEME,
        columns: 2,
        controls: &TIMBRE_DIALS,
    },
    preset: |_| None,
    accepts: |s| {
        catalog::byte(s.value, 127).is_some()
            && (index(s.id).is_some() || catalog::drum_gain(s).is_some())
    },
    create: |rate, options| {
        let kit = Tr808::new(rate, 1).ok_or("invalid TR-808 sample rate")?;
        let mut rack = Rack {
            kit,
            state: KitSound {
                controls: Controls::INITIAL,
                levels: [64; 6],
            },
        };
        for (k, v) in options {
            let descriptor = crate::DESCRIPTORS[..Controls::CCS.len()]
                .iter()
                .find(|d| d.key == k)
                .ok_or_else(|| alloc::format!("unknown tr808 option {k}"))?;
            rack.set(descriptor.ccs[0], catalog::option(k, v, 0..=127)?);
        }
        Ok(Box::new(rack))
    },
};
fn index(id: u16) -> Option<usize> {
    Controls::CCS.iter().position(|cc| u16::from(*cc) == id)
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct KitSound {
    controls: Controls,
    levels: [u8; 6],
}
impl Sound for KitSound {
    fn value(&self, id: u16) -> Option<f32> {
        if let Some(i) = index(id) {
            return Some(f32::from(self.controls.knobs()[i]));
        }
        let (i, _) = catalog::drum_gain(Setting { id, value: 0. })?;
        Some(f32::from(self.levels[i]))
    }
    fn save(&self) -> Vec<u8> {
        catalog::save_settings(
            Controls::CCS
                .into_iter()
                .zip(self.controls.knobs())
                .map(|(cc, v)| Setting {
                    id: u16::from(cc),
                    value: f32::from(v),
                })
                .chain(catalog::gain_settings(self.levels)),
        )
    }
}
struct Rack {
    kit: Tr808,
    state: KitSound,
}
impl Rack {
    fn set(&mut self, cc: u8, v: u8) {
        if DRUM_GAIN_CCS.contains(&cc) {
            let i = usize::from(cc.saturating_sub(DRUM_GAIN_CCS.start));
            self.state.levels[i] = v.min(127);
            self.kit.set_gain(Voice::ALL[i], v);
        } else if let Some(i) = index(u16::from(cc)) {
            let mut knobs = self.state.controls.knobs();
            knobs[i] = v;
            self.state.controls = Controls::from_knobs(knobs);
            self.kit.send(Message::Controls(self.state.controls));
        }
    }
    fn apply(&mut self, input: Input) {
        match input {
            Input::Midi(MidiMessage::On(n)) | Input::Slide(n) => {
                if let Some(m) = Message::note_on(n.number, n.velocity) {
                    self.kit.send(m);
                }
            }
            Input::Reset
            | Input::ClipControl(120 | 123, _)
            | Input::Midi(MidiMessage::Control(120 | 123, _)) => self.kit.send(Message::Stop),
            Input::Midi(MidiMessage::Control(cc, v)) | Input::ClipControl(cc, v) => self.set(cc, v),
            Input::Set(s) => {
                if let (Ok(cc), Some(v)) = (u8::try_from(s.id), catalog::byte(s.value, 127)) {
                    self.set(cc, v);
                }
            }
            _ => (),
        }
    }
    fn render(&mut self, outputs: &mut [&mut [I24]], r: Range<usize>) {
        let (mix, kick) = outputs.split_at_mut(1);
        self.kit
            .render_mix_kick(&mut mix[0][r.clone()], &mut kick[0][r]);
    }
}
impl Process<Input, I24> for Rack {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal; 2]
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Input, I24>) {
        catalog::render_events(self, cx, Self::apply, Self::render);
    }
}
impl Instrument for Rack {
    fn capture(&self, target: &mut Snapshot) {
        target.store(self.state);
    }
    fn restore(&mut self, sound: &[u8]) -> Result<(), String> {
        for s in catalog::load_settings(sound, INSTRUMENT.accepts)? {
            self.apply(Input::Set(s));
        }
        Ok(())
    }
}

#[test]
fn published_kit_controls_edit_the_named_drum() {
    INSTRUMENT.validate_descriptors().expect("808 controls");
    let mut rack = Rack {
        kit: Tr808::new(44_100, 1).expect("sample rate"),
        state: KitSound {
            controls: Controls::INITIAL,
            levels: [64; 6],
        },
    };
    for (voice, descriptor) in Voice::ALL.iter().zip(&INSTRUMENT.descriptors[4..]) {
        assert_eq!(descriptor.ccs, &[voice.gain_cc()]);
        assert_eq!(descriptor.label, voice.label());
    }
    for d in INSTRUMENT.descriptors {
        for value in [0, 63, 127] {
            rack.apply(Input::Midi(MidiMessage::Control(d.ccs[0], value)));
            assert_eq!(rack.state.value(d.id), Some((d.from_midi)(value)));
        }
    }
}
