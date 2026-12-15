//! The instrument parameters edited by the FM-1 performance page.
//!
//! Encoder bindings and LFO routes use the same semantic destinations. The
//! binding profile is static; the selected routes belong to instrument instances.
use crate::{
    bass::Knob as BassKnob,
    fm::Parameter as FmParameter,
    instrument::Part,
    organ::Knob as OrganKnob,
    panel::{Assignment, Channel},
    sampler::Parameter as SampleParameter,
    wavetable::Parameter as WaveParameter,
};
use wavegraph_303::Destination;
use wavegraph_core::component::ComponentStore;
use wavegraph_supersaw::Parameter as SawParameter;

/// An instrument slot and its current assignment, including its generation.
pub(super) type InstrumentId = (Channel, Assignment);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Parameter {
    Bass(Destination),
    Saw(SawParameter),
    SynthCutoff,
    SynthEnvDepth,
    SynthShape,
    Organ(OrganKnob),
    Kick808Tone,
    Kick808Decay,
    Snare808Tone,
    Snappy808,
    Kick909Decay,
    Snare909Decay,
    Clap909Decay,
    Wave(WaveParameter),
    Guitar(u16),
    HooverCutoff,
    HooverSweep,
    HooverPwm,
    HooverChorus,
    Fm(FmParameter),
    Sample(SampleParameter),
}

// An encoder's destination is its component within the instrument's panel
// profile. Unlike the LFO catalog, this table describes physical placement.
impl ComponentStore<usize, Parameter> for Part {
    #[inline(never)]
    fn get(&self, encoder: usize) -> Option<&Parameter> {
        use Parameter::*;
        use wavegraph_guitar::parameter as guitar;
        const BASS: [Parameter; 4] = [
            Bass(BassKnob::PANEL[1].destination()),
            Bass(BassKnob::PANEL[2].destination()),
            Bass(BassKnob::PANEL[3].destination()),
            Bass(BassKnob::PANEL[4].destination()),
        ];
        let bindings: &[Parameter] = match self {
            Self::Bass => &BASS,
            Self::Mono | Self::Polysynth => &[SynthCutoff, SynthEnvDepth, SynthShape],
            Self::Organ => &[
                Organ(OrganKnob::Tone),
                Organ(OrganKnob::Percussion),
                Organ(OrganKnob::Decay),
                Organ(OrganKnob::Release),
            ],
            Self::Tr808 => &[Kick808Tone, Kick808Decay, Snare808Tone, Snappy808],
            Self::Tr909 => &[Kick909Decay, Snare909Decay, Clap909Decay],
            Self::Supersaw => &[
                Saw(SawParameter::Cutoff),
                Saw(SawParameter::Resonance),
                Saw(SawParameter::Detune),
                Saw(SawParameter::Mix),
            ],
            Self::Wavetable => &[
                Wave(WaveParameter::Start),
                Wave(WaveParameter::End),
                Wave(WaveParameter::Time),
                Wave(WaveParameter::Mode),
            ],
            Self::Hoover => &[HooverCutoff, HooverSweep, HooverPwm, HooverChorus],
            Self::Guitar => &[
                Guitar(guitar::DEPTH),
                Guitar(guitar::DELAY),
                Guitar(guitar::RISE),
                Guitar(guitar::RETURN),
            ],
            Self::Fm => &[
                Fm(FmParameter::Ratio),
                Fm(FmParameter::Index),
                Fm(FmParameter::Decay),
                Fm(FmParameter::Feedback),
            ],
            Self::Sampler => &[
                Sample(SampleParameter::Cutoff),
                Sample(SampleParameter::Resonance),
                Sample(SampleParameter::EnvAmount),
                Sample(SampleParameter::Velocity),
            ],
        };
        bindings.get(encoder)
    }
}
