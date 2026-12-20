//! Rack construction, articulation, and native-unit editing for a 303 instance.
extern crate alloc;
use crate::ui::rack::{self, RackDial};
use crate::{
    FactoryPreset, Message, Muffler, Parameter, Performance, Tb303, Waveform,
    ui::{cutoff, dial},
};
use alloc::{boxed::Box, string::String, vec::Vec};
use core::ops::Range;
use wavegraph_core::sample::I24;
use wavegraph_core::{
    Port, Preset, Process, ProcessContext, midi::MidiMessage, parameter::ManualPolicy,
};
use wavegraph_instrument::{
    self as catalog, Canvas, Control, Faceplate, Instrument, InstrumentDefinition, Layout,
    Message as Input, Notes, Setting, Snapshot, Sound,
};
use wavegraph_ui::{Colorable, Point, Rect};

/// The 303's portable catalog entry. Each instance owns its slide gate and program.
pub static INSTRUMENT: InstrumentDefinition = InstrumentDefinition {
    kind: "tb303",
    name: "TB-303 Bass Line",
    inputs: &[],
    outputs: &["out"],
    notes: Notes::Bass,
    parameters: CONTROLS,
    descriptors: crate::DESCRIPTORS,
    faceplate: &BassPanel,
    accepts: |s| Message::from_catalog_setting(s).is_some(),
    preset: |i| FactoryPreset::ALL.get(i).map(Preset::name),
    create: |rate, options| {
        #[allow(
            clippy::cast_precision_loss,
            reason = "Desktop sample rates fit in the f32 significand."
        )]
        let mut synth = Tb303::new(rate as f32)
            .with_compact_ladder()
            .with_output_gain(0.125)
            .with_idle_suspension();
        for (key, value) in options {
            synth.apply(bass_option(key, value)?);
        }
        let program = Performance::new(synth.program()).ok_or("invalid 303 program")?;
        Ok(Box::new(Bass {
            synth,
            program,
            slide: false,
        }))
    },
};

impl Message {
    /// Erase the Rust message type at the catalog boundary, preserving native units.
    #[must_use]
    pub fn catalog_setting(self) -> Option<Setting> {
        let parameter = Parameter::from_message(self)?;
        let value = self.native_value()?;
        Some(Setting {
            id: u16::from(parameter.cc()),
            value,
        })
    }
}

fn parameter(id: u16) -> Option<Parameter> {
    Parameter::from_cc(u8::try_from(id).ok()?)
}

impl Message {
    /// Decode a validated catalog setting in the instrument's native units.
    #[must_use]
    pub fn from_catalog_setting(setting: Setting) -> Option<Self> {
        parameter(setting.id)?.from_native(setting.value)
    }
}

impl Sound for Performance {
    fn value(&self, id: u16) -> Option<f32> {
        self.effective(parameter(id)?).native_value()
    }
    fn state(&self, id: u16) -> Option<wavegraph_core::parameter::State> {
        Some(self.state(parameter(id)?))
    }
    fn save(&self) -> Vec<u8> {
        catalog::save_settings(
            Parameter::ALL
                .into_iter()
                .filter_map(|p| self.base().message(p).catalog_setting()),
        )
    }
}

struct Bass {
    synth: Tb303,
    program: Performance,
    slide: bool,
}

impl Bass {
    fn apply(&mut self, input: Input) {
        use MidiMessage::{Control as C, Off, On};
        let message = match input {
            Input::Preset(i) => {
                if let Some(&preset) = FactoryPreset::ALL.get(i) {
                    self.program.recall(preset, |m| self.synth.apply(m));
                }
                return;
            }
            Input::Set(setting) => {
                let Some(m) = Message::from_catalog_setting(setting) else {
                    return;
                };
                let Some(p) = parameter(setting.id) else {
                    return;
                };
                if self.program.effective(p) == m {
                    return;
                }
                self.program.edit(m, ManualPolicy::TakeOver)
            }
            Input::ClipControl(cc, v) => {
                Parameter::from_cc(cc).and_then(|p| self.program.automate(p, v))
            }
            Input::EndClip => {
                self.program.release_clip(|m| self.synth.apply(m));
                return;
            }
            Input::Reset => {
                self.program.release_clip(|m| self.synth.apply(m));
                self.slide = false;
                Some(Message::Reset)
            }
            Input::Midi(On(note)) | Input::Slide(note) => Some(Message::NoteOn {
                note: note.number,
                accent: note.velocity >= 100,
                slide: self.slide || matches!(input, Input::Slide(_)),
            }),
            Input::Midi(Off(note)) => Some(Message::NoteOff(note)),
            Input::Midi(C(120 | 123, _)) => {
                self.slide = false;
                Some(Message::Reset)
            }
            Input::Midi(C(102, v)) => {
                self.slide = v >= 64;
                None
            }
            Input::Midi(C(cc, v)) => Parameter::from_cc(cc)
                .and_then(|p| self.program.manual(p, v, ManualPolicy::TakeOver)),
        };
        if let Some(m) = message {
            self.synth.apply(m);
        }
    }
    fn render(&mut self, outputs: &mut [&mut [I24]], frames: Range<usize>) {
        self.synth.process(&mut ProcessContext {
            frames: frames.len(),
            inputs: &[],
            outputs: &mut [&mut outputs[0][frames]],
            events: &[],
            emit: &mut Err,
        });
    }
}

impl Process<Input, I24> for Bass {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Input, I24>) {
        catalog::render_events(self, cx, Self::apply, Self::render);
    }
}

impl Instrument for Bass {
    fn capture(&self, target: &mut Snapshot) {
        target.store(self.program);
    }
    fn restore(&mut self, sound: &[u8]) -> Result<(), String> {
        let mut program = *self.program.base();
        for s in catalog::load_settings(sound, INSTRUMENT.accepts)? {
            program.set(Message::from_catalog_setting(s).ok_or("invalid 303 setting")?);
        }
        self.program
            .recall_program(program, |m| self.synth.apply(m));
        Ok(())
    }
}

struct BassPanel;

impl BassPanel {
    fn dials(layout: Layout) -> impl Iterator<Item = (RackDial, &'static Control)> {
        let placement = match layout {
            Layout::Folded => rack::Layout::Folded,
            Layout::Expanded => rack::Layout::Expanded { compact: 0. },
        };
        (0..rack::DIALS.len()).filter_map(move |i| {
            let dial = placement.dial((0., 0.), i)?;
            let control = CONTROLS
                .iter()
                .find(|c| c.id == u16::from(dial.parameter.cc()))?;
            Some((dial, control))
        })
    }
}
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Rack legends and hit tests use bounded panel coordinates."
)]
impl Faceplate for BassPanel {
    fn size(&self, layout: Layout) -> (u32, u32) {
        (730, if layout == Layout::Folded { 58 } else { 70 })
    }
    fn paint(&self, layout: Layout, sound: &Snapshot, target: &mut Canvas<'_>) {
        let (width, height) = self.size(layout);
        let colors = Tb303::COLOR_SCHEME;
        let Ok(()) = target.fill_rect(
            Rect {
                origin: Point::new(0, 0),
                width,
                height,
            },
            colors.face,
        );
        catalog::label(target, "TB-303", Point::new(12, 12), colors.ink);
        catalog::label(target, "BASS LINE", Point::new(12, 27), colors.ink);
        for (dial, control) in Self::dials(layout) {
            let Ok(()) = dial.paint_body(target);
            let position = (control.position)(sound.value(control.id).unwrap_or_default());
            let Ok(()) = dial.paint_pointer(target, position);
            let x = (dial.center.0 as i32).saturating_sub(
                i32::try_from(control.label.len())
                    .unwrap_or(0)
                    .saturating_mul(3),
            );
            catalog::label(
                target,
                control.label,
                Point::new(x, dial.legend().0 as i32),
                colors.ink,
            );
        }
    }
    fn hit(&self, layout: Layout, point: Point) -> Option<&'static Control> {
        Self::dials(layout)
            .find(|(dial, _)| dial.contains(point.x as f32, point.y as f32))
            .map(|(_, control)| control)
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Dial positions span zero to 127 and panel scaling factors are finite constants."
)]
const CONTROLS: &[Control] = &[
    Control::new(
        Parameter::Cutoff.descriptor(),
        cutoff::position,
        cutoff::frequency,
    ),
    Control::new(
        Parameter::Resonance.descriptor(),
        |v| v * 127.,
        |p| p / 127.,
    ),
    Control::new(
        Parameter::EnvMod.descriptor(),
        |v| dial::position(Message::EnvOctaves(v)).unwrap_or_default(),
        dial::env_octaves,
    ),
    Control::new(
        Parameter::Decay.descriptor(),
        |v| dial::position(Message::DecaySeconds(v)).unwrap_or_default(),
        dial::decay_seconds,
    ),
    Control::new(Parameter::Accent.descriptor(), |v| v * 127., |p| p / 127.),
    Control::new(
        Parameter::Tuning.descriptor(),
        |v| 64. + v / 12. * if v < 0. { 64. } else { 63. },
        crate::program::tuning_semitones,
    ),
    Control::new(
        Parameter::Attack.descriptor(),
        |v| v * 127. / 0.06,
        |p| 0.06 * p / 127.,
    ),
    Control::new(
        Parameter::Waveform.descriptor(),
        |v| v * 127.,
        |p| if p < 64. { 0. } else { 1. },
    ),
    Control::new(
        Parameter::Muffler.descriptor(),
        |v| v * 63.5,
        |p| {
            if p < 43. {
                0.
            } else if p < 85. {
                1.
            } else {
                2.
            }
        },
    ),
    Control::new(
        Parameter::Overdrive.descriptor(),
        |v| v * 127.,
        |p| p / 127.,
    ),
];

fn bass_option(key: &str, value: &str) -> Result<Message, String> {
    let number = |parameter: Parameter| {
        let d = parameter.descriptor();
        catalog::option(key, value, d.min..=d.max)
    };
    Ok(match key {
        "wave" => Message::Waveform(match value {
            "square" => Waveform::Square,
            "saw" => Waveform::Sawtooth,
            _ => return Err("wave must be saw or square".into()),
        }),
        "cutoff" => Message::CutoffHz(number(Parameter::Cutoff)?),
        "resonance" => Message::Resonance(number(Parameter::Resonance)?),
        "env" => Message::EnvOctaves(number(Parameter::EnvMod)?),
        "decay" => Message::DecaySeconds(number(Parameter::Decay)?),
        "attack" => Message::AttackSeconds(number(Parameter::Attack)?),
        "accent" => Message::Accent(number(Parameter::Accent)?),
        "overdrive" => Message::Overdrive(number(Parameter::Overdrive)?),
        "muffler" => Message::Muffler(match value {
            "off" => Muffler::Off,
            "1" => Muffler::One,
            "2" => Muffler::Two,
            _ => return Err("muffler must be off, 1 or 2".into()),
        }),
        _ => return Err(alloc::format!("unknown tb303 option {key}")),
    })
}
