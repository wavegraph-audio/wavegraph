//! Per-channel modulation routing. The oscillator emits one bipolar float per audio block.
use crate::{
    fm::Parameter as FmParameter,
    instrument::{Part, Track},
    organ::Knob as OrganKnob,
    panel::CHANNELS,
    parameter::{InstrumentId, Parameter},
    sampler::Parameter as SampleParameter,
    wavetable::Parameter as WaveParameter,
};
use wavegraph_303::Destination;
use wavegraph_core::component::ComponentStore;
use wavegraph_guitar::parameter as guitar;
use wavegraph_lfo::{Lfo, Shape};
use wavegraph_supersaw::Parameter as SawParameter;

const SHAPES: [Shape; 4] = [Shape::Sine, Shape::Triangle, Shape::Saw, Shape::Square];

/// A configured route belongs to the LFO of the current instrument assignment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ModulationRoute {
    Bass(Destination),
    Offset { parameter: Parameter, span: u8 },
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Target {
    pub(super) name: &'static str,
    pub(super) route: ModulationRoute,
}

const fn offset(name: &'static str, parameter: Parameter, span: u8) -> Target {
    Target {
        name,
        route: ModulationRoute::Offset { parameter, span },
    }
}

const fn bass(name: &'static str, target: Destination) -> Target {
    Target {
        name,
        route: ModulationRoute::Bass(target),
    }
}

const BASS: &[Target] = &[
    bass("PITCH", Destination::Pitch),
    bass("CUTOFF", Destination::Cutoff),
    bass("RESONANCE", Destination::Resonance),
    bass("ENV MOD", Destination::EnvMod),
    bass("DECAY", Destination::Decay),
    bass("ACCENT", Destination::Accent),
    bass("ATTACK", Destination::Attack),
    bass("OVERDRIVE", Destination::Overdrive),
];
const SYNTH: &[Target] = &[
    offset("CUTOFF", Parameter::SynthCutoff, 18),
    offset("ENV DEPTH", Parameter::SynthEnvDepth, 50),
    offset("SHAPE", Parameter::SynthShape, 50),
];
const ORGAN: &[Target] = &[
    offset("TONE", Parameter::Organ(OrganKnob::Tone), 64),
    offset("PERCUSSION", Parameter::Organ(OrganKnob::Percussion), 64),
    offset("CLICK DECAY", Parameter::Organ(OrganKnob::Decay), 40),
    offset("RELEASE", Parameter::Organ(OrganKnob::Release), 64),
];
const TR808: &[Target] = &[
    offset("KICK TONE", Parameter::Kick808Tone, 64),
    offset("KICK DECAY", Parameter::Kick808Decay, 64),
    offset("SNARE TONE", Parameter::Snare808Tone, 64),
    offset("SNAPPY", Parameter::Snappy808, 64),
];
const TR909: &[Target] = &[
    offset("KICK DECAY", Parameter::Kick909Decay, 50),
    offset("SNARE DECAY", Parameter::Snare909Decay, 50),
    offset("CLAP DECAY", Parameter::Clap909Decay, 50),
];
const SUPERSAW: &[Target] = &[
    offset("CUTOFF", Parameter::Saw(SawParameter::Cutoff), 18),
    offset("RESONANCE", Parameter::Saw(SawParameter::Resonance), 64),
    offset("DETUNE", Parameter::Saw(SawParameter::Detune), 64),
    offset("SAW MIX", Parameter::Saw(SawParameter::Mix), 64),
];
const WAVETABLE: &[Target] = &[
    offset("SCAN START", Parameter::Wave(WaveParameter::Start), 64),
    offset("SCAN END", Parameter::Wave(WaveParameter::End), 64),
    offset("TIME / ATTACK", Parameter::Wave(WaveParameter::Time), 16),
    offset("SCAN MODE", Parameter::Wave(WaveParameter::Mode), 2),
];
const GUITAR: &[Target] = &[
    offset("BEND DEPTH", Parameter::Guitar(guitar::DEPTH), 2),
    offset("BEND DELAY", Parameter::Guitar(guitar::DELAY), 30),
    offset("BEND RISE", Parameter::Guitar(guitar::RISE), 15),
    offset("BEND RETURN", Parameter::Guitar(guitar::RETURN), 15),
];

const HOOVER: &[Target] = &[
    offset("CUTOFF", Parameter::HooverCutoff, 64),
    offset("PITCH SWEEP", Parameter::HooverSweep, 64),
    offset("PWM DEPTH", Parameter::HooverPwm, 64),
    offset("CHORUS RATE", Parameter::HooverChorus, 64),
];
const FM: &[Target] = &[
    offset("MOD INDEX", Parameter::Fm(FmParameter::Index), 64),
    offset("FEEDBACK", Parameter::Fm(FmParameter::Feedback), 64),
    offset("RATIO", Parameter::Fm(FmParameter::Ratio), 3),
    offset("MOD DECAY", Parameter::Fm(FmParameter::Decay), 8),
];
const SAMPLER: &[Target] = &[
    offset("VCF CUTOFF", Parameter::Sample(SampleParameter::Cutoff), 18),
    offset(
        "RESONANCE",
        Parameter::Sample(SampleParameter::Resonance),
        64,
    ),
    offset(
        "ENV AMOUNT",
        Parameter::Sample(SampleParameter::EnvAmount),
        24,
    ),
    offset("VELOCITY", Parameter::Sample(SampleParameter::Velocity), 24),
];

impl Part {
    #[inline(never)]
    pub(super) const fn lfo_targets(self) -> &'static [Target] {
        match self {
            Self::Bass => BASS,
            Self::Mono | Self::Polysynth => SYNTH,
            Self::Organ => ORGAN,
            Self::Tr808 => TR808,
            Self::Tr909 => TR909,
            Self::Supersaw => SUPERSAW,
            Self::Wavetable => WAVETABLE,
            Self::Hoover => HOOVER,
            Self::Guitar => GUITAR,
            Self::Fm => FM,
            Self::Sampler => SAMPLER,
        }
    }
}

// Tenths of a Hz; finer steps at slow rates.
const RATES: [u8; 21] = [
    1, 2, 3, 4, 5, 7, 10, 15, 20, 25, 30, 35, 40, 45, 50, 60, 70, 80, 100, 150, 200,
];
// Number of sixteenth notes per LFO cycle, spanning two bars to one sixteenth.
const LENGTHS: [u8; 6] = [32, 16, 8, 4, 2, 1];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Controls {
    pub enabled: bool,
    pub depth: u8,
    pub sync: bool,
    shape: u8,
    // Index into this instrument's modulation catalog, not its encoder bindings.
    target: u8,
    rate: u8,
    division: u8,
}

impl Controls {
    pub const INITIAL: Self = Self {
        enabled: false,
        depth: 32,
        sync: false,
        shape: 0,
        target: 0,
        rate: 14,
        division: 3,
    };

    #[inline(never)]
    pub fn edit(
        &mut self,
        part: Part,
        select: i8,
        [shape, rate, depth, target]: [i8; 4],
        toggle: bool,
    ) {
        if select != 0 {
            self.sync = select > 0;
        }
        self.enabled ^= toggle;
        self.shape = self.shape.saturating_add_signed(shape).min(3);
        if self.sync {
            self.division = self.division.saturating_add_signed(rate).min(5);
        } else {
            self.rate = self.rate.saturating_add_signed(rate).min(20);
        }
        self.depth = self.depth.saturating_add_signed(depth).min(127);
        self.target = self.target.saturating_add_signed(target).min(
            u8::try_from(part.lfo_targets().len().saturating_sub(1)).expect("small target bank"),
        );
    }

    pub fn shape(self) -> Shape {
        SHAPES[usize::from(self.shape)]
    }

    #[cfg(target_os = "none")]
    pub(super) fn panel_positions(self, part: Part) -> [(u8, u8); 4] {
        [
            (self.shape, (SHAPES.len() - 1) as u8),
            if self.sync {
                (self.division, (LENGTHS.len() - 1) as u8)
            } else {
                (self.rate, (RATES.len() - 1) as u8)
            },
            (self.depth, 127),
            (self.target, (part.lfo_targets().len() - 1) as u8),
        ]
    }
    #[cfg(target_os = "none")]
    pub fn target(self, part: Part) -> Target {
        part.lfo_targets()[usize::from(self.target)]
    }

    pub fn tick(self, clock: &mut Lfo, bpm: u16, restart: bool, frames: usize) -> Option<f32> {
        if !self.enabled {
            return None;
        }
        if restart {
            clock.reset();
        }
        clock.set_frequency(self.frequency(bpm));
        clock.shape = self.shape();
        clock
            .tick(frames)
            .map(|e| e.message * (f32::from(self.depth) / 127.0))
    }
    pub fn tenths_hz(self) -> u8 {
        RATES[usize::from(self.rate)]
    }
    pub fn frequency(self, bpm: u16) -> f32 {
        if self.sync {
            f32::from(bpm) / (15.0 * f32::from(LENGTHS[usize::from(self.division)]))
        } else {
            f32::from(self.tenths_hz()) * 0.1
        }
    }

    #[cfg(target_os = "none")]
    pub fn division_name(self) -> &'static str {
        ["2 bars", "1 bar", "1/2", "1/4", "1/8", "1/16"][usize::from(self.division)]
    }
}

/// View the configured routes in the host's existing track snapshots.
/// Disabled LFOs retain their configuration. A replaced assignment cannot
/// be looked up with its old identity.
#[derive(Clone, Copy, Debug)]
pub(super) struct Routes<'a>(pub(super) &'a [Track; CHANNELS]);

impl ComponentStore<InstrumentId, ModulationRoute> for Routes<'_> {
    fn get(&self, (channel, assignment): InstrumentId) -> Option<&ModulationRoute> {
        let track = &self.0[channel.index()];
        if track.assignment != assignment {
            return None;
        }
        assignment
            .part
            .lfo_targets()
            .get(usize::from(track.lfo.target))
            .map(|target| &target.route)
    }
}

pub(super) type ParameterOffset = wavegraph_lfo::ParameterOffset<InstrumentId, Parameter>;
