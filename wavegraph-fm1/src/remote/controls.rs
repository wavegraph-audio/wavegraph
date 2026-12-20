//! Exact controls for the FM-1 bindings. UI and USB writes meet in the input
//! task. A read samples one parameter on the DSP worker, without performing an edit.

use crate::{
    bass,
    instrument::{Part, Track},
    panel::Channel,
    sequencer::pattern::Automation,
};
use wavegraph_core::parameter::{Descriptor, ParameterOwner, State};
use wavegraph_remote::v2::Target;

// On this host CC18 belongs to the external TB-03 delay. The native muffler
// remains independently editable. Keep the FM-1's exact tuning conversion.
const BASS: &[Descriptor] = &{
    use wavegraph_303::{DESCRIPTORS, Parameter};
    let mut d = *DESCRIPTORS
        .first_chunk::<{ DESCRIPTORS.len() }>()
        .expect("whole bass catalog");
    d[Parameter::Muffler as usize].ccs = &[];
    d[Parameter::Tuning as usize].from_midi = bass::tuning;
    d
};

impl Part {
    pub(crate) fn descriptors(self) -> &'static [Descriptor] {
        match self {
            Self::Bass => BASS,
            Self::Guitar => wavegraph_guitar::DESCRIPTORS,
            Self::Wavetable => wavegraph_wavetable::DESCRIPTORS,
            Self::Tr808 => wavegraph_808::DESCRIPTORS,
            Self::Tr909 => wavegraph_909::DESCRIPTORS,
            _ => &[],
        }
    }

    fn fader(self, id: u16) -> Option<usize> {
        match self {
            Self::Tr808 => wavegraph_808::Voice::ALL
                .iter()
                .position(|v| u16::from(v.gain_cc()) == id),
            Self::Tr909 => wavegraph_909::Voice::ALL
                .iter()
                .position(|v| u16::from(v.gain_cc()) == id),
            _ => None,
        }
    }
}

fn knob808(id: u16) -> Option<usize> {
    wavegraph_808::Controls::CCS
        .iter()
        .position(|&cc| u16::from(cc) == id)
}

impl Track {
    /// Only validated native settings and the instrument's own CC table reach here.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "808 controls and kit faders are checked seven-bit integers"
    )]
    pub(crate) fn set_native(&mut self, id: u16, value: f32) {
        let part = self.assignment.part;
        if let Some(index) = part.fader(id) {
            self.set_drum_level(index, value as u8);
            return;
        }
        match part {
            Part::Bass => {
                if let Some(message) = bass_parameter(id).and_then(|p| p.from_native(value)) {
                    self.bass.edit(message, &mut self.voice);
                }
            }
            Part::Guitar => self.set_guitar(id, value),
            Part::Wavetable => {
                self.wave_program_mut().scan.set(id, value);
            }
            Part::Tr808 => {
                if let Some(i) = knob808(id) {
                    let mut knobs = self.drums808.knobs();
                    knobs[i] = value as u8;
                    self.drums808 = wavegraph_808::Controls::from_knobs(knobs);
                }
            }
            Part::Tr909 => {
                use wavegraph_909::Setting;
                match parameter909(id).and_then(|p| p.from_native(value)) {
                    Some(Setting::KickTuneHz(hz)) => self.tune909 = Some(hz.to_bits()),
                    Some(Setting::KickDecay(v)) => self.decay909[0] = v,
                    Some(Setting::SnareDecay(v)) => self.decay909[1] = v,
                    Some(Setting::ClapDecay(v)) => self.decay909[2] = v,
                    None => (),
                }
            }
            _ => (),
        }
    }

    pub(crate) fn map_control(&mut self, cc: u8, value: u8) {
        let part = self.assignment.part;
        for d in part.descriptors() {
            if d.ccs.contains(&cc) {
                self.set_native(d.id, (d.from_midi)(value));
            }
        }
    }

    fn value(&self, id: u16) -> Option<f32> {
        let part = self.assignment.part;
        if let Some(index) = part.fader(id) {
            return Some(f32::from(self.drum_mix().levels[index]));
        }
        match part {
            Part::Bass => {
                let parameter = bass_parameter(id)?;
                self.bass
                    .program(self.voice)
                    .message(parameter)
                    .native_value()
            }
            Part::Guitar => self.guitar().0.native_value(id),
            Part::Wavetable => self.wave_program().scan.value(id),
            Part::Tr808 => Some(f32::from(self.drums808.knobs()[knob808(id)?])),
            Part::Tr909 => {
                use wavegraph_909::Parameter;
                Some(match parameter909(id)? {
                    Parameter::KickTune => self.tune909.map_or_else(
                        || wavegraph_909::Controls::with_decay(0).kick_hz(),
                        f32::from_bits,
                    ),
                    Parameter::KickDecay => f32::from(self.decay909[0]),
                    Parameter::SnareDecay => f32::from(self.decay909[1]),
                    Parameter::ClapDecay => f32::from(self.decay909[2]),
                })
            }
            _ => None,
        }
    }
}

fn bass_parameter(id: u16) -> Option<wavegraph_303::Parameter> {
    wavegraph_303::Parameter::from_cc(u8::try_from(id).ok()?)
}
fn parameter909(id: u16) -> Option<wavegraph_909::Parameter> {
    wavegraph_909::Parameter::from_cc(u8::try_from(id).ok()?)
}

/// There is at most one pending observation. A failed DAC submission cannot
/// acknowledge a read. Carry its identity across the two-core render slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Probe {
    pub(super) target: Target,
    pub(super) parameter: u16,
    pub(super) state: Option<State>,
}

impl Probe {
    pub(crate) fn capture(
        &mut self,
        tracks: &[Track; super::CHANNELS],
        graph: &crate::instrument::Instrument<'_>,
    ) {
        let channel = Channel::ALL[usize::from(self.target.node)];
        let track = &tracks[channel.index()];
        if track.assignment.generation == self.target.generation {
            self.state = self.read(track, graph.bass_automation(channel).map(|(_, a)| a));
        }
    }

    fn read(self, track: &Track, automation: Option<Automation>) -> Option<State> {
        let base = track.value(self.parameter)?;
        if track.assignment.part == Part::Bass
            && let Some(parameter) = bass_parameter(self.parameter)
            && let Some(clip) = automation
        {
            let owner = clip.owner(parameter);
            let effective = if owner == ParameterOwner::Clip {
                let cc = parameter.cc();
                bass::midi_parameter(cc, clip.get(cc)?)?.native_value()?
            } else {
                base
            };
            return Some(State {
                base,
                effective,
                owner,
            });
        }
        Some(State::program(base))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::Assignment;

    #[test]
    fn every_advertised_native_domain_and_mapping_round_trips() {
        for part in [
            Part::Bass,
            Part::Wavetable,
            Part::Tr808,
            Part::Tr909,
            Part::Guitar,
        ] {
            let mut track = Track::new(Assignment::new(part));
            for d in part.descriptors() {
                assert!(track.value(d.id).is_some());
                for value in [d.max, d.min] {
                    track.set_native(d.id, value);
                    assert_eq!(track.value(d.id), Some(value), "{part:?} {}", d.key);
                }
                for &cc in d.ccs {
                    for v in 0..=127 {
                        let mut keys = crate::keys::Keys::<1>::new();
                        keys.midi(
                            Channel::One,
                            crate::keys::MidiAction::Control(cc, v),
                            &mut track,
                        );
                        let expected = (d.from_midi)(v);
                        let actual = track.value(d.id).expect("control");
                        assert_eq!(actual, expected, "{part:?} {}", d.key);
                    }
                }
            }
        }
    }

    #[test]
    fn clip_ownership_survives_queries_and_edits() {
        let mut track = Track::new(Assignment::new(Part::Bass));
        let probe = Probe {
            target: Target {
                node: 0,
                generation: 0,
                revision: 1,
                session: 7,
            },
            parameter: 74,
            state: None,
        };
        let mut clip = Automation::EMPTY;
        clip.set(74, 0);
        track.set_native(74, 315.125);
        assert_eq!(
            probe.read(&track, Some(clip)),
            Some(State {
                base: 315.125,
                effective: 62.,
                owner: ParameterOwner::Clip
            })
        );
        clip.set(74, 127);
        assert_eq!(
            probe.read(&track, Some(clip)).expect("next clip").effective,
            8000.
        );
        assert_eq!(probe.read(&track, None), Some(State::program(315.125)));
    }
}
