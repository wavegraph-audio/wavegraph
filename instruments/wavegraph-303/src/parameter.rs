//! Native parameter edits and controller discovery shared by hosts.
use crate::{Message, Muffler, Parameter, Performance, Waveform};
use wavegraph_core::parameter::{Descriptor, State};

// Bind the conversion to the same typed parameter as the saved ID. In
// particular, MIDI uses whole Hz while an absolute edit can retain fractions.
macro_rules! control {
    ($parameter:ident, $key:literal, $label:literal, $unit:literal, $min:expr, $max:expr $(, $choice:literal)*) => {{
        let choices: &[&str] = &[$($choice),*];
        Descriptor {
            unit: $unit,
            min: $min,
            max: $max,
            choices,
            integer: !choices.is_empty(),
            from_midi: |v| program_value(Parameter::$parameter.message(v)),
            ..Descriptor::controller::<{Parameter::$parameter.cc()}>($key, $label)
        }
    }};
}

fn program_value(message: Message) -> f32 {
    message.native_value().expect("program parameter")
}

/// Editable controls in [program order](Parameter::ALL). Bounds describe
/// panel edits. Calibrated DSP programs may have a wider native range.
pub const DESCRIPTORS: &[Descriptor] = &[
    control!(Cutoff, "cutoff", "CUTOFF", "Hz", 62., 8000.),
    control!(Resonance, "resonance", "RESONANCE", "ratio", 0., 1.),
    control!(EnvMod, "env_mod", "ENV MOD", "octaves", 0., 6.),
    control!(Decay, "decay", "DECAY", "s", 0.05, 2.),
    control!(Tuning, "tuning", "TUNING", "semitones", -12., 12.),
    control!(Attack, "attack", "ATTACK", "s", 0., 0.06),
    control!(Accent, "accent", "ACCENT", "ratio", 0., 1.),
    control!(Overdrive, "overdrive", "OVERDRIVE", "ratio", 0., 1.),
    control!(
        Waveform, "waveform", "WAVEFORM", "", 0., 1., "saw", "square"
    ),
    control!(Muffler, "muffler", "MUFFLER", "", 0., 2., "off", "1", "2"),
];

impl Parameter {
    /// Description for the corresponding native setting.
    #[must_use]
    pub const fn descriptor(self) -> &'static Descriptor {
        &DESCRIPTORS[self as usize]
    }

    /// Decode an absolute control edit in native units. Use the descriptor
    /// to check panel bounds before submitting an external edit.
    #[must_use]
    pub fn from_native(self, v: f32) -> Option<Message> {
        let message = match self {
            Self::Cutoff => Message::CutoffHz(v),
            Self::Resonance => Message::Resonance(v),
            Self::EnvMod => Message::EnvOctaves(v),
            Self::Decay => Message::DecaySeconds(v),
            Self::Tuning => Message::TuningSemitones(v),
            Self::Attack => Message::AttackSeconds(v),
            Self::Accent => Message::Accent(v),
            Self::Overdrive => Message::Overdrive(v),
            Self::Waveform => Message::Waveform(match v {
                0. => Waveform::Sawtooth,
                1. => Waveform::Square,
                _ => return None,
            }),
            Self::Muffler => Message::Muffler(match v {
                0. => Muffler::Off,
                1. => Muffler::One,
                2. => Muffler::Two,
                _ => return None,
            }),
        };
        message.is_valid().then_some(message)
    }
}

impl Message {
    /// Read a program control without quantizing its value to MIDI.
    #[must_use]
    pub const fn native_value(self) -> Option<f32> {
        Some(match self {
            Self::CutoffHz(v)
            | Self::Resonance(v)
            | Self::EnvOctaves(v)
            | Self::DecaySeconds(v)
            | Self::TuningSemitones(v)
            | Self::AttackSeconds(v)
            | Self::Accent(v)
            | Self::Overdrive(v) => v,
            Self::Waveform(Waveform::Sawtooth) | Self::Muffler(Muffler::Off) => 0.,
            Self::Waveform(Waveform::Square) | Self::Muffler(Muffler::One) => 1.,
            Self::Muffler(Muffler::Two) => 2.,
            _ => return None,
        })
    }
}

impl Performance {
    /// Capture both layers and their owner without modifying the program.
    #[must_use]
    pub fn state(&self, parameter: Parameter) -> State {
        State {
            base: program_value(self.base().message(parameter)),
            effective: program_value(self.effective(parameter)),
            owner: self.owner(parameter),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_core::parameter::ParameterOwner;

    #[test]
    fn each_midi_position_describes_the_native_message() {
        for p in Parameter::ALL {
            let d = p.descriptor();
            assert_eq!(d.id, u16::from(p.cc()));
            assert_eq!(d.ccs, &[p.cc()]);
            for v in 0..=127 {
                let value = (d.from_midi)(v);
                assert!(d.accepts(value), "{} {value}", d.key);
                assert_eq!(p.from_native(value), Some(p.message(v)));
            }
        }
        assert!(!Parameter::Waveform.descriptor().accepts(0.5));
        assert!(!Parameter::Muffler.descriptor().accepts(3.));
        assert!(!Parameter::Cutoff.descriptor().accepts(f32::NAN));
    }

    #[test]
    fn inspecting_a_fine_setting_under_a_clip_leaves_automation_active() {
        let p = Parameter::Cutoff;
        let mut base = crate::Program::from(crate::FactoryPreset::AcidHouse);
        base.cutoff_hz = 315.125;
        let mut program = Performance::new(base).expect("valid patch");
        assert_eq!(program.automate(p, 127), Some(Message::CutoffHz(8000.)));
        let state = program.state(p);
        assert_eq!(state.owner, ParameterOwner::Clip);
        assert_eq!(state.base, 315.125);
        assert_eq!(state.effective, 8000.);
        assert_eq!(program.automate(p, 0), Some(Message::CutoffHz(62.)));
        assert_eq!(program.release(p), Some(Message::CutoffHz(315.125)));
    }

    #[cfg(feature = "catalog")]
    #[test]
    fn reject_ambiguous_parameter_tables() {
        let mut definition = crate::INSTRUMENT;
        definition.validate_descriptors().expect("303 controls");
        const DUPLICATE_ID: &[Descriptor] = &[
            Descriptor {
                key: "other",
                ..DESCRIPTORS[0]
            },
            DESCRIPTORS[0],
        ];
        definition.descriptors = DUPLICATE_ID;
        definition.parameters = &[];
        assert!(definition.validate_descriptors().is_err());
        const DUPLICATE_KEY: &[Descriptor] = &[
            Descriptor {
                key: "cutoff",
                ..DESCRIPTORS[1]
            },
            DESCRIPTORS[0],
        ];
        definition.descriptors = DUPLICATE_KEY;
        assert!(definition.validate_descriptors().is_err());
    }
}
