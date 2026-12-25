//! Four assignable instrument nodes feed the shared effect send/return graph.

#[cfg(test)]
use crate::fx::BassFx;
use crate::sampler::Program as SampleProgram;
use crate::wavetable::Program as WaveProgram;
use crate::{
    arp,
    bass::{Control, Controls, Knob, PresetSelection, presets::PRESETS},
    bumper::Cue,
    envelope::{EnvelopeControls, EnvelopeTarget},
    fx::{BeatEffect, Device, FilterSettings, Fx, INSERT_SLOTS, Insert, InsertKind},
    keys::{HitLog, PolyKey, transpose},
    lfo::{ModulationRoute, ParameterOffset, Routes},
    mixer::{Mixer, Sends},
    panel::{Assignment, CHANNELS, Channel, Navigation, View, turn_index},
    parameter::Parameter,
    sequencer::{
        BankPosition, DrumKits, DrumLamp, DrumMachine, DrumMessage, PatternPlayer, Position,
        Sequencer, Transport,
        pattern::{Automation, Slot},
    },
};
use fm1_controls::turn_bounded;
use heapless::Vec;
use wavegraph_303::{Message as BassMessage, Tb303};
use wavegraph_909::Voice as Drum;
use wavegraph_arp::{Destination as ArpDestination, NoteLane, NoteSource};
use wavegraph_core::component::ComponentStore;
use wavegraph_core::sample::I24;
use wavegraph_dsp::{
    Event, Port, Process, ProcessContext,
    bytecode::{Error, Patch, Program},
    midi::MidiMessage,
};
use wavegraph_fm::{Fm, Message as FmMessage};
use wavegraph_fx::{
    BeatClock, ChannelMixer, FlangerControls, MasterBus, MasterControls, Message as FxMessage,
    MixerMessage, Slicer, SlicerControls, StepPattern,
};
use wavegraph_guitar::{
    Message as GuitarMessage, Params as GuitarParams, Tone as GuitarTone, parameter as guitar,
};
use wavegraph_hoover::{Hoover, Message as HooverMessage, Patch as HooverPatch};
use wavegraph_monosynth::{
    FilterEnvelopeSource, Message as MonoMessage, Monosynth, PwmRate, Tuning, Waveform,
};
use wavegraph_sampler::{PitchedMessage as SampleMessage, PitchedSampler};
use wavegraph_supersaw::{Message as SawMessage, Parameter as SawParameter, Supersaw};
#[cfg(test)]
use wavegraph_voices::Chord;
use wavegraph_voices::{VoiceMode, keyboard::POLYPHONY};
use wavegraph_wavetable::{Message as WaveMessage, PRESETS as WAVE_PRESETS, Scan, Wavetable};

type Polysynth<'a> = wavegraph_polysynth::Polysynth<'a, POLYPHONY>;

const _: () = assert!(wavegraph_sampler::POLYPHONY == POLYPHONY);
const _: () = assert!(wavegraph_guitar::POLYPHONY == POLYPHONY);

const MONO_WAVEFORMS: [(Waveform, &[u8]); 4] = [
    (Waveform::Sine, b"SINE    "),
    (Waveform::Triangle, b"TRIANGLE"),
    (Waveform::Sawtooth, b"SAWTOOTH"),
    (Waveform::Square, b"SQUARE  "),
];

pub(super) const MAX_CUTOFF_STEP: u8 = 66;
// Two semitones per detent, rounded to the nearest Hz from 20 kHz down.
pub(super) const CUTOFF_HZ: [u16; MAX_CUTOFF_STEP as usize + 1] = [
    10, 11, 12, 14, 16, 17, 20, 22, 25, 28, 31, 35, 39, 44, 49, 55, 62, 70, 78, 88, 98, 110, 124,
    139, 156, 175, 197, 221, 248, 278, 313, 351, 394, 442, 496, 557, 625, 702, 787, 884, 992, 1114,
    1250, 1403, 1575, 1768, 1984, 2227, 2500, 2806, 3150, 3536, 3969, 4454, 5000, 5612, 6300, 7071,
    7937, 8909, 10000, 11225, 12599, 14142, 15874, 17818, 20000,
];

/// The saved pattern IDs live in sequencer::edit, independent of picker order.
/// GLO uses `Part::ALL` for its alphabetical display order.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Part {
    #[default]
    Mono,
    Bass,
    Tr909,
    Tr808,
    Supersaw,
    Wavetable,
    Fm,
    Sampler,
    Hoover,
    Polysynth,
    Guitar,
}

impl Part {
    /// Keep the GLO instrument list in alphabetical order by its on-screen name.
    pub(super) const ALL: [Self; 11] = [
        Self::Fm,
        Self::Guitar,
        Self::Hoover,
        Self::Mono,
        Self::Polysynth,
        Self::Sampler,
        Self::Supersaw,
        Self::Bass,
        Self::Tr808,
        Self::Tr909,
        Self::Wavetable,
    ];

    pub(super) const fn is_kit(self) -> bool {
        matches!(self, Self::Tr808 | Self::Tr909)
    }

    pub(super) const fn slides(self) -> bool {
        matches!(self, Self::Bass | Self::Guitar)
    }

    pub(super) const fn is_polyphonic(self) -> bool {
        self.has_voice_modes() || matches!(self, Self::Sampler | Self::Polysynth)
    }

    pub(super) const fn has_voice_modes(self) -> bool {
        matches!(
            self,
            Self::Supersaw | Self::Wavetable | Self::Fm | Self::Hoover | Self::Guitar
        )
    }

    pub(super) const fn uses_house_patterns(self, waveform: u8, mode: VoiceMode) -> bool {
        match self {
            Self::Wavetable => {
                crate::wavetable::is_organ(waveform) && matches!(mode, VoiceMode::Chord(_))
            }
            Self::Sampler => waveform == crate::assets::HOUSE_M7,
            _ => false,
        }
    }

    pub(super) fn note_on(self, strike: Note, slide: bool) -> Message {
        let Note {
            number: note,
            velocity,
        } = strike;
        match self {
            Self::Sampler => Message::Sampler(SampleMessage::NoteOn(strike)),
            Self::Mono | Self::Polysynth => MonoMessage::NoteOn { note, velocity }.into(),
            Self::Wavetable => WaveMessage::NoteOn { note, velocity }.into(),
            Self::Fm => FmMessage::NoteOn { note, velocity }.into(),
            Self::Guitar => Message::Guitar(GuitarMessage::note_on(strike, slide)),
            Self::Hoover => HooverMessage::NoteOn { note, velocity }.into(),
            Self::Supersaw => SawMessage::NoteOn { note, velocity }.into(),
            Self::Bass => BassMessage::note_on(strike, slide).into(),
            Self::Tr808 | Self::Tr909 => unreachable!("drum kits take triggers"),
        }
    }

    pub(super) fn note_off(self, note: u8) -> Message {
        match self {
            Self::Sampler => Message::Sampler(SampleMessage::NoteOff(note)),
            Self::Mono | Self::Polysynth => MonoMessage::NoteOff(note).into(),
            Self::Wavetable => WaveMessage::NoteOff(note).into(),
            Self::Fm => FmMessage::NoteOff(note).into(),
            Self::Guitar => Message::Guitar(GuitarMessage::NoteOff(note)),
            Self::Hoover => HooverMessage::NoteOff(note).into(),
            Self::Supersaw => SawMessage::NoteOff(note).into(),
            Self::Bass => BassMessage::NoteOff(note).into(),
            Self::Tr808 | Self::Tr909 => unreachable!("drum kits take triggers"),
        }
    }

    pub(super) fn drum(self, note: u8) -> Option<Drum> {
        match self {
            Self::Tr808 => {
                wavegraph_808::Voice::from_midi_note(note).map(|v| self.pads()[v as usize])
            }
            Self::Tr909 => Drum::from_midi_note(note),
            _ => None,
        }
    }

    pub(super) const fn pads(self) -> &'static [Drum] {
        match self {
            // Keep the original four panel keys. The shared sixth lane holds the cowbell.
            Self::Tr808 => &[
                Drum::Kick,
                Drum::Snare,
                Drum::ClosedHat,
                Drum::OpenHat,
                Drum::Clap,
                Drum::Ride,
            ],
            Self::Tr909 => &Drum::ALL,
            _ => &[],
        }
    }

    pub(super) fn pad_note(self, voice: Drum) -> u8 {
        if self == Self::Tr808 {
            crate::sequencer::voice808(voice).midi_note()
        } else {
            voice.midi_note()
        }
    }

    fn picker_index(self) -> i8 {
        let row = Self::ALL
            .iter()
            .position(|&part| part == self)
            .expect("instrument in GLO picker");
        i8::try_from(row).expect("small instrument catalog")
    }

    pub(super) fn turn(&mut self, detents: i8) {
        let index = turn_index(self.picker_index(), detents, Self::ALL.len());
        *self = Self::ALL[usize::from(index)];
    }

    #[cfg(any(target_os = "none", test))]
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Mono => "MONOSYNTH",
            Self::Polysynth => "POLYSYNTH",
            Self::Bass => "TB-303",
            Self::Tr909 => "TR-909",
            Self::Tr808 => "TR-808",
            Self::Supersaw => "SUPER SAW",
            Self::Wavetable => "WAVETABLE",
            Self::Fm => "FM SYNTH",
            Self::Hoover => "HOOVER",
            Self::Guitar => "GUITAR",
            Self::Sampler => "SAMPLER",
        }
    }
}

pub(super) use wavegraph_dsp::midi::Note;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Gate {
    pub(super) note: Option<Note>,
    // Distinguish a fresh strike from legato even when a short gap fits inside one DMA block.
    pub(super) phrase: u32,
}

impl Gate {
    /// Both pressing a second key and uncovering an older key keep the
    /// same phrase. Lifting the last finger breaks it, even within one block.
    pub(super) fn legato_from(self, old: Self) -> bool {
        old.note.is_some() && self.note.is_some() && self.phrase == old.phrase
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Voice {
    pub(super) waveform: u8,
    pub(super) cutoff_step: u8,
    pub(super) gate: Gate,
    pub(super) transpose: i8,
}

impl Voice {
    pub(super) const INITIAL: Self = Self {
        waveform: 0,
        cutoff_step: MAX_CUTOFF_STEP - 12, // 5 kHz

        gate: Gate {
            note: None,
            phrase: 0,
        },
        transpose: 0,
    };

    pub(super) fn turn_waveform(&mut self, part: Part, detents: i8) {
        self.waveform = match part {
            Part::Mono | Part::Polysynth => turn_index(self.waveform, detents, 4),
            Part::Sampler => crate::assets::samples().turn(self.waveform, detents),
            Part::Bass => turn_index(self.waveform, detents, 2),
            // Wavetable also changes the keyboard and amp in Track::select_wave.
            Part::Wavetable => self.waveform,
            Part::Tr808 | Part::Tr909 | Part::Supersaw | Part::Fm | Part::Hoover | Part::Guitar => {
                0
            }
        };
    }

    pub(super) fn turn_cutoff(&mut self, detents: i8) {
        self.cutoff_step = turn_bounded(self.cutoff_step, detents, 1, 0..=MAX_CUTOFF_STEP);
    }

    pub(super) fn cutoff_hz(self) -> u16 {
        CUTOFF_HZ[usize::from(self.cutoff_step)]
    }

    pub(super) fn mono_waveform(self) -> (Waveform, &'static [u8]) {
        MONO_WAVEFORMS[usize::from(self.waveform)]
    }

    pub(super) fn sample_name(self) -> &'static [u8; 9] {
        &crate::assets::SAMPLE_NAMES[usize::from(self.waveform)]
    }

    pub(super) fn sounding(self) -> Option<Note> {
        self.gate.note.map(|note| transpose(note, self.transpose))
    }

    pub(super) fn note_name(self) -> [u8; 4] {
        self.sounding()
            .map_or(*b"--  ", |note| Self::pitch_name(note.number))
    }

    pub(super) fn pitch_name(note: u8) -> [u8; 4] {
        const NAMES: [[u8; 2]; 12] = [
            *b"C ", *b"C#", *b"D ", *b"D#", *b"E ", *b"F ", *b"F#", *b"G ", *b"G#", *b"A ", *b"A#",
            *b"B ",
        ];
        let [letter, accidental] = NAMES[usize::from(note % 12)];
        let [octave, tail] = match (note / 12).checked_sub(1) {
            Some(octave) => [b'0'.saturating_add(octave), b' '],
            None => *b"-1",
        };
        if accidental == b'#' {
            [letter, accidental, octave, tail]
        } else {
            [letter, octave, tail, b' ']
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SawControls {
    pub(super) resonance: u8,
    pub(super) detune: u8,
    pub(super) mix: u8,
    pub(super) filter_envelope: EnvelopeControls,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SynthControls {
    pub(super) envelope: EnvelopeControls,
    pub(super) source: FilterEnvelopeSource,
    pub(super) depth: u8,
    pub(super) shape: u8,
    pub(super) pwm_rate: PwmRate,
}

impl SynthControls {
    const INITIAL: Self = Self {
        envelope: EnvelopeControls::new(wavegraph_monosynth::Adsr::GATE),
        source: FilterEnvelopeSource::Amp,
        depth: 0,
        shape: 0,
        pwm_rate: PwmRate::OFF,
    };
}

/// Both wheels drive one live pitch offset. Keep the last one at its
/// original resolution until the instrument converts it to semitones.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GuitarWheel {
    Mod(u8),
    Pitch(i16),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum GuitarMode {
    #[default]
    Slide,
    Poly,
}

impl GuitarMode {
    #[cfg(target_os = "none")]
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Slide => "SLIDE",
            Self::Poly => "POLY",
        }
    }
}

// Only the assigned instrument uses this storage. Every channel snapshot carries a copy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Bank {
    Synth(SynthControls),
    Hoover(HooverPatch, HooverPage),
    Guitar(GuitarParams, GuitarWheel, GuitarMode),
    None,
    Kit(DrumHits, DrumMix),
    Wave(crate::wavetable::Programs),
    Sampler(
        [SampleProgram; crate::assets::SAMPLE_NAMES.len()],
        crate::sampler::Pads,
    ),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HooverPage {
    Times,
    Levels,
    Dco,
    Tone,
}
impl HooverPage {
    fn turn(self, delta: i16) -> Self {
        let pages = [Self::Times, Self::Levels, Self::Dco, Self::Tone];
        pages[usize::try_from((self as i16).saturating_add(delta).rem_euclid(4))
            .expect("wrapped panel page")]
    }

    // Keep the editable fields and their display ranges in physical knob order.
    pub(super) fn knobs(self, patch: &mut HooverPatch) -> [(&mut u8, u8); 4] {
        match self {
            Self::Times => patch.times.each_mut().map(|time| (time, 127)),
            Self::Levels => {
                let [a, b, c] = &mut patch.levels;
                [(a, 127), (b, 127), (c, 127), (&mut patch.resonance, 127)]
            }
            Self::Dco => [
                (&mut patch.pulse_wave, 3),
                (&mut patch.saw_wave, 5),
                (&mut patch.sub_wave, 5),
                (&mut patch.sub_level, 3),
            ],
            Self::Tone => [
                (&mut patch.hpf, 3),
                (&mut patch.filter_env, 127),
                (&mut patch.pwm_rate, 127),
                (&mut patch.noise, 3),
            ],
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DrumHits {
    pub(super) panel: HitLog<8>,
    pub(super) midi: HitLog<32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DrumPage {
    Shape,
    Levels1,
    Levels2,
}

impl DrumPage {
    pub(super) const fn level_offset(self) -> Option<usize> {
        match self {
            Self::Shape => None,
            Self::Levels1 => Some(0),
            Self::Levels2 => Some(3),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DrumMix {
    pub(super) page: DrumPage,
    /// MIDI fader positions in the kit's panel-pad order. 64 is unity.
    pub(super) levels: [u8; 6],
}

impl DrumMix {
    const INITIAL: Self = Self {
        page: DrumPage::Shape,
        levels: [64; 6],
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Track {
    pub(super) lfo: crate::lfo::Controls,
    pub(super) arp: arp::Controls,
    pub(super) arp_revision: u32,
    pub(super) assignment: Assignment,
    pub(super) voice: Voice,
    bank: Bank,
    pub(super) bass: Controls,
    pub(super) bass_preset: PresetSelection,
    pub(super) inserts: [Insert; INSERT_SLOTS],
    pub(super) polyphony: crate::panel::Polyphony,
    pub(super) fm: crate::fm::Controls,
    pub(super) saw: SawControls,
    pub(super) poly_keys: [PolyKey; POLYPHONY],
    pub(super) voice_envelope: EnvelopeControls,
    pub(super) envelope_target: EnvelopeTarget,
    pub(super) voice_tap: bool,
    pub(super) drums808: wavegraph_808::Controls,
    pub(super) decay909: [u8; 3],
    /// Optional exact kick frequency, stored as bits for snapshot comparison.
    pub(super) tune909: Option<u32>,
}

impl Track {
    pub(super) const fn new(assignment: Assignment) -> Self {
        Self {
            lfo: crate::lfo::Controls::INITIAL,
            arp: arp::Controls::INITIAL,
            arp_revision: 0,
            assignment,
            voice: match assignment.part {
                Part::Wavetable => Voice {
                    transpose: WAVE_PRESETS[0].transpose,
                    ..Voice::INITIAL
                },
                Part::Polysynth => Voice {
                    waveform: 2,     // Sawtooth
                    cutoff_step: 34, // 496 Hz
                    ..Voice::INITIAL
                },
                _ => Voice::INITIAL,
            },
            bass: Controls::INITIAL,
            bass_preset: PresetSelection::FIRST,
            inserts: Insert::factory(assignment.part),
            polyphony: match (assignment.part, WAVE_PRESETS[0].mode) {
                (Part::Wavetable, VoiceMode::Chord(chord)) => crate::panel::Polyphony::chord(chord),
                _ => crate::panel::Polyphony::INITIAL,
            },
            fm: crate::fm::Controls::INITIAL,
            poly_keys: [PolyKey::EMPTY; POLYPHONY],
            voice_envelope: match assignment.part {
                Part::Supersaw => EnvelopeControls::SUPER_SAW_AMP,
                Part::Wavetable => EnvelopeControls::new(WAVE_PRESETS[0].envelope),
                _ => EnvelopeControls::INITIAL,
            },
            bank: match assignment.part {
                Part::Mono => Bank::Synth(SynthControls::INITIAL),
                Part::Polysynth => Bank::Synth(SynthControls {
                    envelope: EnvelopeControls::new(wavegraph_monosynth::Adsr {
                        attack_us: 2_000,
                        decay_us: 220_000,
                        sustain_percent: 20,
                        release_us: 160_000,
                    }),
                    depth: 65,
                    ..SynthControls::INITIAL
                }),
                Part::Hoover => Bank::Hoover(HooverPatch::DOMINATOR, HooverPage::Times),
                Part::Guitar => Bank::Guitar(
                    GuitarParams::NINE_PM,
                    GuitarWheel::Mod(0),
                    GuitarMode::Slide,
                ),
                Part::Tr808 | Part::Tr909 => Bank::Kit(
                    DrumHits {
                        panel: HitLog::EMPTY,
                        midi: HitLog::EMPTY,
                    },
                    DrumMix::INITIAL,
                ),
                Part::Wavetable => Bank::Wave(crate::wavetable::Programs::INITIAL),
                Part::Sampler => Bank::Sampler(SampleProgram::BANK, crate::sampler::Pads::INITIAL),
                _ => Bank::None,
            },
            envelope_target: EnvelopeTarget::Amp,
            saw: SawControls {
                resonance: 0,
                detune: wavegraph_supersaw::DEFAULT_DETUNE,
                mix: wavegraph_supersaw::DEFAULT_MIX,
                filter_envelope: EnvelopeControls::SUPER_SAW_FILTER,
            },
            voice_tap: matches!(
                assignment.part,
                Part::Bass
                    | Part::Tr808
                    | Part::Tr909
                    | Part::Supersaw
                    | Part::Wavetable
                    | Part::Fm
                    | Part::Hoover
                    | Part::Guitar
                    | Part::Sampler
                    | Part::Polysynth
            ),
            drums808: wavegraph_808::Controls::INITIAL,
            decay909: [crate::sequencer::DECAY_909; 3],
            tune909: None,
        }
    }

    #[cfg(test)]
    #[expect(clippy::panic, reason = "Test helper requires a sidechain in slot one")]
    fn bass_fx(&mut self) -> &mut BassFx {
        let Insert::Compressor(fx) = &mut self.inserts[0] else {
            panic!("expected a sidechain in slot one");
        };
        fx
    }

    #[cfg(test)]
    pub(super) const TEST_TRACKS: [Self; CHANNELS] = {
        let a = Navigation::SYNTH_RACK.rack.assignments;
        [
            Self::new(a[0]),
            Self::new(a[1]),
            Self::new(a[2]),
            Self::new(a[3]),
        ]
    };

    pub(super) fn rack(a: [Assignment; CHANNELS]) -> [Self; CHANNELS] {
        [
            Self::factory(Channel::One, a[0]),
            Self::factory(Channel::Two, a[1]),
            Self::factory(Channel::Three, a[2]),
            Self::factory(Channel::Four, a[3]),
        ]
    }

    // Share this constructor between startup and PRESETS. Inlining the
    // four startup calls bakes a full rack into the firmware again.
    #[cfg_attr(target_os = "none", inline(never))]
    pub(super) fn factory(channel: Channel, assignment: Assignment) -> Self {
        let bass = matches!(assignment.part, Part::Bass);
        let selection = if bass && matches!(channel, Channel::Two) {
            PresetSelection::SECOND
        } else {
            PresetSelection::FIRST
        };
        let sound = &PRESETS[selection.index as usize];
        let track = Self::new(assignment);
        Self {
            bass_preset: selection,
            bass: sound.controls,
            inserts: if bass { sound.inserts } else { track.inserts },
            voice: Voice {
                waveform: if bass {
                    sound.waveform
                } else {
                    track.voice.waveform
                },
                ..track.voice
            },
            ..track
        }
    }

    pub(super) const fn uses_house_patterns(&self) -> bool {
        self.assignment
            .part
            .uses_house_patterns(self.voice.waveform, self.polyphony.mode)
    }

    pub(super) const fn guitar(&self) -> (GuitarParams, GuitarWheel) {
        match self.bank {
            Bank::Guitar(params, wheel, _) => (params, wheel),
            _ => (GuitarParams::NINE_PM, GuitarWheel::Mod(0)),
        }
    }

    pub(super) const fn guitar_mode(&self) -> GuitarMode {
        match self.bank {
            Bank::Guitar(_, _, mode) => mode,
            _ => GuitarMode::Slide,
        }
    }

    pub(super) fn edit_voice_mode(&mut self, select: i8, algorithm: i8, sel: bool, knob1: i8) {
        if let Bank::Guitar(_, _, mode) = &mut self.bank {
            if (select & 1 != 0) != sel {
                *mode = match *mode {
                    GuitarMode::Slide => GuitarMode::Poly,
                    GuitarMode::Poly => GuitarMode::Slide,
                };
            }
        } else {
            self.polyphony.edit(select, algorithm, sel, knob1);
        }
    }

    pub(super) fn set_guitar_wheel(&mut self, value: GuitarWheel) {
        if let Bank::Guitar(_, wheel, _) = &mut self.bank {
            *wheel = value;
        }
    }

    pub(super) fn set_guitar(&mut self, id: u16, value: f32) {
        if let Bank::Guitar(params, ..) = &mut self.bank {
            params.set(id, value);
        }
    }

    #[cfg(target_os = "none")]
    pub(super) const fn hoover_page(&self) -> HooverPage {
        if let Bank::Hoover(_, page) = self.bank {
            page
        } else {
            HooverPage::Times
        }
    }
    pub(super) const fn hoover_patch(&self) -> HooverPatch {
        if let Bank::Hoover(patch, _) = self.bank {
            patch
        } else {
            HooverPatch::DOMINATOR
        }
    }

    pub(super) const fn synth_controls(&self) -> SynthControls {
        match self.bank {
            Bank::Synth(filter) => filter,
            _ => SynthControls::INITIAL,
        }
    }

    fn pump_panel(&self) -> bool {
        self.assignment.part == Part::Bass && PRESETS[usize::from(self.bass_preset.index)].spatial
    }

    pub(super) fn turn_select(&mut self, detents: i8) {
        if self.amen_slices() {
            return;
        }
        match self.assignment.part {
            Part::Mono
            | Part::Polysynth
            | Part::Supersaw
            | Part::Wavetable
            | Part::Fm
            | Part::Hoover
            | Part::Guitar
            | Part::Sampler => {
                // Allow the lower organ register in every voice mode. Even
                // an idle SELECT scan must leave the factory pitch intact.
                let low = if self.assignment.part == Part::Wavetable
                    && crate::wavetable::is_organ(self.voice.waveform)
                {
                    WAVE_PRESETS[0].transpose
                } else {
                    -12
                };
                self.voice.transpose = self.voice.transpose.saturating_add(detents).clamp(low, 12);
            }
            Part::Bass | Part::Tr808 | Part::Tr909 => (),
        }
    }

    /// Instrument swaps retain channel effects and the last selected 303 sound.
    pub(super) fn reassign(&mut self, channel: Channel, assignment: Assignment) {
        let inserts = self.inserts;
        let preset = self.bass_preset;
        *self = Self::factory(channel, assignment);
        self.inserts = inserts;
        self.bass_preset = preset;
        if assignment.part == Part::Bass {
            let sound = PRESETS[usize::from(preset.index)];
            self.bass = sound.controls;
            self.voice.waveform = sound.waveform;
        }
    }

    /// Apply the retained strip settings. A new assignment invalidates held keys.
    pub(super) fn sync_strip(
        &mut self,
        channel: Channel,
        nav: &Navigation,
        fx: &mut Fx,
        mixer: &mut Mixer,
        alternate: &mut Sends,
    ) -> bool {
        let i = channel.index();
        let assignment = nav.rack.assignments[i];
        let changed = self.assignment != assignment;
        let preset = nav.bass_presets[i];

        // A skipped scan can deliver a 303 recall and a swap together.
        // Apply the recall to the regular strip sends, even when the
        // picker is already auditioning Guitar in the latest snapshot.
        if changed && self.assignment.part == Part::Guitar {
            alternate.swap(&mut mixer.0[i]);
        }
        if self.bass_preset != preset {
            PRESETS[usize::from(preset.index)].apply_beat_fx(channel, fx, mixer);
        }
        if changed {
            self.reassign(channel, assignment);
            if assignment.part == Part::Guitar {
                alternate.swap(&mut mixer.0[i]);
            }
        }
        self.sync_panel(preset, nav.insert_kinds[i]);
        changed
    }

    /// Consume a preset once, then honor later insert picker changes in the same snapshot.
    pub(super) fn sync_panel(
        &mut self,
        preset: PresetSelection,
        kinds: [InsertKind; INSERT_SLOTS],
    ) {
        if self.bass_preset != preset {
            let sound = PRESETS[usize::from(preset.index)];
            if self.assignment.part == Part::Bass {
                let slide = self.bass.slide;
                self.bass = sound.controls;
                self.bass.slide = slide;
                self.voice.waveform = sound.waveform;
            }
            // A queued recall can arrive after GLO reassigns the channel. Its effect
            // settings still belong to this channel, even though the voice changed.
            self.inserts = sound.inserts;
            self.bass_preset = preset;
        }
        for (insert, kind) in self.inserts.iter_mut().zip(kinds) {
            if insert.kind() != kind {
                *insert = kind.initial(self.assignment.part);
            }
        }
    }

    pub(super) fn turn_algorithm(
        &mut self,
        view: View,
        bass_control: Option<Control>,
        detents: i8,
    ) {
        if self.assignment.part == Part::Bass {
            // Navigation owns preset recalls; this path only edits a selected control.
            match bass_control {
                Some(Control::Knob(knob)) => self.bass.turn(knob, detents),
                Some(Control::Muffler) => self.bass.turn_muffler(detents),
                Some(Control::Waveform) => {
                    self.voice.waveform = turn_bounded(self.voice.waveform, detents, 1, 0..=1);
                }
                None => (),
            }
        } else if let Bank::Synth(filter) = &mut self.bank
            && view == View::Envelope
        {
            if self.envelope_target == EnvelopeTarget::Modulation && detents != 0 {
                filter.source = if detents > 0 {
                    FilterEnvelopeSource::Amp
                } else {
                    FilterEnvelopeSource::Filter
                };
            }
        } else if let Bank::Guitar(params, _, mode) = &mut self.bank {
            if view == View::Scope && detents != 0 {
                self.voice.waveform = turn_index(
                    self.voice.waveform,
                    detents,
                    wavegraph_guitar::PRESETS.len(),
                );
                *params = wavegraph_guitar::PRESETS[usize::from(self.voice.waveform)].params;
                *mode = match params.tone {
                    GuitarTone::Glass | GuitarTone::Bass => GuitarMode::Slide,
                    GuitarTone::Nylon => GuitarMode::Poly,
                };
            } else if view == View::Envelope {
                params.turn(guitar::DEPTH, detents);
            }
        } else if self.assignment.part == Part::Hoover {
            if view == View::Scope && detents != 0 {
                self.voice.waveform =
                    turn_index(self.voice.waveform, detents, HooverPatch::PRESETS.len());
                self.bank = Bank::Hoover(
                    HooverPatch::PRESETS[usize::from(self.voice.waveform)].1,
                    HooverPage::Times,
                );
            }
        } else if self.assignment.part == Part::Fm {
            if view == View::Scope {
                self.fm.select(detents);
            } else if self.envelope_target == EnvelopeTarget::Pitch {
                self.fm.turn_depth(detents);
            }
        } else if self.assignment.part == Part::Wavetable {
            self.select_wave(turn_index(self.voice.waveform, detents, WAVE_PRESETS.len()));
        } else if self.assignment.part != Part::Sampler || view != View::Envelope {
            self.voice.turn_waveform(self.assignment.part, detents);
        }
    }

    #[cfg(test)]
    pub(super) fn turn_knobs(&mut self, detents: [i8; 4]) {
        self.edit_panel(View::Scope, 0, detents, false);
    }

    #[inline(never)]
    fn turn_bound_knobs(
        &mut self,
        bindings: &impl ComponentStore<usize, Parameter>,
        view: View,
        detents: [i8; 4],
    ) {
        let mode = Parameter::Wave(crate::wavetable::Parameter::Mode);
        let wavetable = self.assignment.part == Part::Wavetable;
        if wavetable {
            // Scan mode determines the meaning of the time parameter. Resolve
            // it first, regardless of which encoder is bound to it.
            for (i, delta) in detents.into_iter().enumerate() {
                if bindings.get(i) == Some(&mode) {
                    self.adjust_parameter(mode, delta, Some(view));
                }
            }
        }
        for (i, delta) in detents.into_iter().enumerate() {
            if let Some(&parameter) = bindings.get(i)
                && parameter != mode
            {
                self.adjust_parameter(parameter, delta, Some(view));
            }
        }
        if wavetable && let Some(index) = detents.iter().rposition(|&delta| delta != 0) {
            self.wave_program_mut().cursor = u8::try_from(index).expect("four encoders");
        }
    }

    /// Numbered encoders supply their page. LFO offsets use native steps.
    #[inline(never)]
    fn adjust_parameter(&mut self, parameter: Parameter, delta: i8, page: Option<View>) {
        use Parameter::*;
        let part = self.assignment.part;
        let add = |value: &mut u8, max| *value = turn_bounded(*value, delta, 1, 0..=max);
        match parameter {
            SynthCutoff if matches!(part, Part::Mono | Part::Polysynth) => {
                self.voice.turn_cutoff(delta);
            }
            SynthEnvDepth | SynthShape if matches!(part, Part::Mono | Part::Polysynth) => {
                if let Bank::Synth(filter) = &mut self.bank {
                    let value = if parameter == SynthEnvDepth {
                        &mut filter.depth
                    } else {
                        &mut filter.shape
                    };
                    add(value, 100);
                }
            }
            SynthPwmRate => {
                // ALGORITHM runs first, so a simultaneous K4 edit follows
                // the new waveform. Preserve the last rate away from square.
                if let Bank::Synth(synth) = &mut self.bank
                    && self.voice.mono_waveform().0 == Waveform::Square
                {
                    synth.pwm_rate = synth.pwm_rate.turn(delta);
                }
            }
            Saw(parameter) if part == Part::Supersaw => match parameter {
                SawParameter::Cutoff => self.voice.turn_cutoff(delta),
                SawParameter::Resonance => add(&mut self.saw.resonance, 127),
                SawParameter::Detune => add(&mut self.saw.detune, 127),
                SawParameter::Mix => add(&mut self.saw.mix, 127),
            },
            Guitar(id) => {
                if let Bank::Guitar(params, ..) = &mut self.bank {
                    params.turn(id, delta);
                }
            }
            HooverCutoff | HooverSweep | HooverPwm | HooverChorus if part == Part::Hoover => {
                if let Bank::Hoover(p, _) = &mut self.bank {
                    let value = match parameter {
                        HooverCutoff => &mut p.cutoff,
                        HooverSweep => &mut p.sweep,
                        HooverPwm => &mut p.pwm,
                        HooverChorus => &mut p.chorus,
                        _ => unreachable!("Hoover parameter"),
                    };
                    add(value, 127);
                }
            }
            Fm(parameter) if part == Part::Fm => self.fm.adjust(parameter, delta),
            Wave(parameter) if part == Part::Wavetable => {
                self.wave_program_mut().adjust(parameter, delta);
            }
            Bass(destination) if part == Part::Bass => {
                if let Some(knob) = Knob::from_destination(destination) {
                    if page == Some(View::Scope) {
                        self.bass.sweep(knob, delta);
                    } else {
                        self.bass.turn(knob, delta);
                    }
                }
            }
            Kick808Tone if part == Part::Tr808 => add(&mut self.drums808.kick_tone, 127),
            Kick808Decay if part == Part::Tr808 => add(&mut self.drums808.kick_decay, 127),
            Snare808Tone if part == Part::Tr808 => add(&mut self.drums808.snare_tone, 127),
            Snappy808 if part == Part::Tr808 => add(&mut self.drums808.snappy, 127),
            Sample(parameter) if part == Part::Sampler => {
                self.sample_program_mut().adjust(parameter, delta);
            }
            Kick909Decay if part == Part::Tr909 => add(&mut self.decay909[0], 100),
            Snare909Decay if part == Part::Tr909 => add(&mut self.decay909[1], 100),
            Clap909Decay if part == Part::Tr909 => add(&mut self.decay909[2], 100),
            // A parameter for a different instrument cannot edit this one.
            _ => (),
        }
    }

    pub(super) fn drum_hits_mut(&mut self) -> Option<&mut DrumHits> {
        if let Bank::Kit(hits, _) = &mut self.bank {
            Some(hits)
        } else {
            None
        }
    }

    pub(super) const fn drum_mix(&self) -> DrumMix {
        match &self.bank {
            Bank::Kit(_, mix) => *mix,
            _ => DrumMix::INITIAL,
        }
    }

    pub(super) fn set_drum_level(&mut self, index: usize, level: u8) {
        if let Bank::Kit(_, mix) = &mut self.bank {
            mix.levels[index] = level;
        }
    }

    pub(super) fn amen_slices(&self) -> bool {
        self.assignment.part == Part::Sampler
            && self.voice.waveform == 0
            && self.sample_program().playback.mode == wavegraph_sampler::PlaybackMode::Slice
    }

    pub(super) fn sample_pads(&self) -> crate::sampler::Pads {
        match &self.bank {
            Bank::Sampler(_, pads) => *pads,
            _ => crate::sampler::Pads::INITIAL,
        }
    }

    pub(super) fn select_slice(&mut self, note: u8) {
        if self.amen_slices()
            && let Bank::Sampler(_, pads) = &mut self.bank
        {
            pads.select(note);
        }
    }

    pub(super) fn key_transpose(&self) -> i8 {
        if self.amen_slices() {
            0
        } else {
            self.voice.transpose
        }
    }

    pub(super) fn sample_program(&self) -> SampleProgram {
        match &self.bank {
            Bank::Sampler(bank, _) => bank[usize::from(self.voice.waveform)],
            _ => SampleProgram::DRY,
        }
    }

    fn sample_program_mut(&mut self) -> &mut SampleProgram {
        let Bank::Sampler(bank, _) = &mut self.bank else {
            unreachable!("sampler assignment")
        };
        &mut bank[usize::from(self.voice.waveform)]
    }

    fn select_wave(&mut self, index: u8) {
        use crate::wavetable::is_organ;
        if let Bank::Wave(bank) = &mut self.bank {
            if is_organ(self.voice.waveform) != is_organ(index) {
                core::mem::swap(&mut self.polyphony, &mut bank.polyphony);
                core::mem::swap(&mut self.voice.transpose, &mut bank.transpose);
                core::mem::swap(&mut self.voice_envelope, &mut bank.amp);
            }
            self.voice.waveform = index;
        }
    }

    pub(super) fn wave_program_mut(&mut self) -> &mut WaveProgram {
        let Bank::Wave(bank) = &mut self.bank else {
            unreachable!("wavetable assignment")
        };
        &mut bank.programs[usize::from(self.voice.waveform)]
    }

    /// Apply one scan. SELECT owns the selection even when a dedicated knob moves.
    pub(super) fn edit_instrument(
        &mut self,
        nav: &Navigation,
        select: i8,
        algorithm: i8,
        knobs: [i8; 4],
        sel: bool,
    ) {
        self.turn_algorithm(nav.view, nav.bass_control(), algorithm);
        self.edit_panel(nav.view, select, knobs, sel);
    }

    pub(super) fn edit_panel(&mut self, view: View, select: i8, knobs: [i8; 4], sel: bool) {
        let part = self.assignment.part;
        match (view, part) {
            (View::SampleEdit, Part::Sampler) => {
                self.turn_select(select);
                let Bank::Sampler(bank, pads) = &mut self.bank else {
                    unreachable!("sampler editor")
                };
                let slot = self.voice.waveform;
                bank[usize::from(slot)].edit(knobs, (slot == 0).then_some(pads));
            }
            (View::Envelope, Part::Guitar) => {
                if let Bank::Guitar(params, ..) = &mut self.bank {
                    for (id, delta) in [guitar::DELAY, guitar::RISE, guitar::HOLD, guitar::RETURN]
                        .into_iter()
                        .zip(knobs)
                    {
                        params.turn(id, delta);
                    }
                }
            }
            (View::Envelope, Part::Hoover) => {
                if let Bank::Hoover(p, page) = &mut self.bank {
                    *page = page.turn(i16::from(select).saturating_add(i16::from(sel)));
                    for ((value, max), delta) in page.knobs(p).into_iter().zip(knobs) {
                        *value = turn_bounded(*value, delta, 1, 0..=max);
                    }
                }
                return;
            }
            (View::Envelope, Part::Sampler) => {
                self.envelope_target = self
                    .envelope_target
                    .turn(i16::from(select).saturating_add(i16::from(sel)), false);
                let target = self.envelope_target;
                self.sample_program_mut().shape(target).turn(knobs);
                return;
            }
            (View::Envelope, part @ (Part::Supersaw | Part::Wavetable | Part::Fm)) => {
                if part == Part::Fm {
                    self.envelope_target = self
                        .envelope_target
                        .turn(i16::from(select).saturating_add(i16::from(sel)), true);
                    self.fm.turn_envelope(self.envelope_target, knobs);
                } else {
                    if select % 2 != 0 || sel {
                        self.envelope_target = self.envelope_target.turn(1, false);
                    }
                    if self.envelope_target == EnvelopeTarget::Amp {
                        self.voice_envelope.turn(knobs);
                    } else if part == Part::Supersaw {
                        self.saw.filter_envelope.turn(knobs);
                    } else {
                        self.wave_program_mut().position_envelope.turn(knobs);
                    }
                }
                return;
            }
            (View::Envelope, Part::Tr808 | Part::Tr909) => {
                let Bank::Kit(_, mix) = &mut self.bank else {
                    unreachable!("drum envelope editor")
                };
                let page = (mix.page as i16)
                    .saturating_add(i16::from(select))
                    .saturating_add(i16::from(sel));
                mix.page = match page.rem_euclid(3) {
                    0 => DrumPage::Shape,
                    1 => DrumPage::Levels1,
                    _ => DrumPage::Levels2,
                };
                if let Some(start) = mix.page.level_offset() {
                    for (level, delta) in mix.levels[start..].iter_mut().zip(&knobs[..3]) {
                        *level = turn_bounded(*level, *delta, 1, 0..=127);
                    }
                } else {
                    self.turn_bound_knobs(&part, view, knobs);
                }
                return;
            }
            (View::Envelope, Part::Mono | Part::Polysynth) => {
                self.envelope_target = self
                    .envelope_target
                    .turn(i16::from(select).saturating_add(i16::from(sel)), false);
                if self.envelope_target == EnvelopeTarget::Modulation
                    && let Bank::Synth(filter) = &mut self.bank
                    && filter.source == FilterEnvelopeSource::Filter
                {
                    filter.envelope.turn(knobs);
                } else {
                    self.voice_envelope.turn(knobs);
                }
                return;
            }
            _ => {
                self.turn_select(select);
                self.turn_bound_knobs(&part, view, knobs);
            }
        }
        if sel {
            self.voice_tap = !self.voice_tap;
        }
    }

    pub(super) fn arp_chord_changed(&self, previous: Option<&Self>) -> bool {
        self.arp.enabled
            && previous.is_none_or(|old| {
                !old.arp.enabled
                    || old.assignment != self.assignment
                    || old.arp_revision != self.arp_revision
            })
    }

    // The direct path releases its gates when the arpeggiator takes ownership.
    fn apply_direct(&mut self, channel: Channel, offset: Option<ParameterOffset>) {
        if let Some(offset) = offset {
            offset.apply((channel, self.assignment), |parameter, steps| {
                self.adjust_parameter(parameter, steps, None);
            });
        }
        if self.arp.enabled {
            self.voice.gate = Gate::default();
            self.poly_keys = [PolyKey::EMPTY; POLYPHONY];
        }
    }

    // Only LFO offsets and arpeggiated gates need writable copies of the panel
    // snapshots. Keep both copies off the stack for ordinary edits and recalls.
    #[inline(never)]
    fn adjusted_events(
        &self,
        channel: Channel,
        previous: Option<&Self>,
        offset: Option<ParameterOffset>,
        previous_offset: Option<ParameterOffset>,
    ) -> Result<EventBatch, Error> {
        let mut track = *self;
        track.apply_direct(channel, offset);
        let mut previous = previous.copied();
        if let Some(old) = &mut previous {
            old.apply_direct(channel, previous_offset);
        }
        track.events(previous.as_ref())
    }

    #[inline(never)]
    fn events(&self, old: Option<&Self>) -> Result<EventBatch, Error> {
        let mut events = match self.assignment.part {
            Part::Mono => self.monophonic_events(old),
            Part::Guitar => self.guitar_events(old),
            Part::Polysynth => {
                let mut events = self.mono_controls(old);
                self.poly_key_events(old, &mut events);
                events
            }
            Part::Sampler => self.sampler_events(old),
            Part::Supersaw => {
                let mut events = self.saw_controls(old);
                self.poly_events(old, &mut events);
                events
            }
            Part::Hoover => {
                let mut events = EventBatch::new();
                if old.is_none_or(|p| p.hoover_patch() != self.hoover_patch()) {
                    events
                        .push(at(HooverMessage::Patch(self.hoover_patch())))
                        .map_err(|_| Error::Capacity)?;
                }
                self.poly_events(old, &mut events);
                events
            }
            Part::Fm => {
                let mut events = EventBatch::new();
                if old.is_none_or(|p| p.fm.patch != self.fm.patch) {
                    events
                        .push(at(FmMessage::Patch(self.fm.patch)))
                        .map_err(|_| Error::Capacity)?;
                }
                self.poly_events(old, &mut events);
                events
            }
            Part::Wavetable => self.wave_events(old),
            Part::Bass => self.bass_events(old)?,
            Part::Tr808 | Part::Tr909 => {
                let mut events = EventBatch::new();
                let levels = self.drum_mix().levels;
                if levels != old.map_or(DrumMix::INITIAL.levels, |t| t.drum_mix().levels) {
                    events
                        .push(at(Message::Drum(DrumMessage::Levels(levels))))
                        .map_err(|_| Error::Capacity)?;
                }
                if self.assignment.part == Part::Tr808
                    && old.is_none_or(|t| t.drums808 != self.drums808)
                {
                    events
                        .push(at(Message::Drum(DrumMessage::Controls808(self.drums808))))
                        .map_err(|_| Error::Capacity)?;
                }
                if self.assignment.part == Part::Tr909
                    && old.map_or([crate::sequencer::DECAY_909; 3], |t| t.decay909) != self.decay909
                {
                    events
                        .push(at(Message::Drum(DrumMessage::Decay909(self.decay909))))
                        .map_err(|_| Error::Capacity)?;
                }
                if self.assignment.part == Part::Tr909
                    && let Some(bits) = self.tune909
                    && old.and_then(|t| t.tune909) != self.tune909
                {
                    events
                        .push(at(Message::Drum(DrumMessage::Tune909(bits))))
                        .map_err(|_| Error::Capacity)?;
                }
                events
            }
        };
        if old.is_none() {
            events
                .insert(0, at(Message::Assign(self.assignment)))
                .map_err(|_| Error::Capacity)?;
        }
        Ok(events)
    }

    fn bass_events(&self, old: Option<&Self>) -> Result<EventBatch, Error> {
        let (controls, voice) =
            old.map_or((Controls::INITIAL, Voice::INITIAL), |t| (t.bass, t.voice));
        let mut events = self.bass.events(controls, self.voice, voice);
        let active = self.pump_panel();
        if active != old.is_some_and(Self::pump_panel) {
            events
                .push(at(Message::ParallelBass(active)))
                .map_err(|_| Error::Capacity)?;
        }
        Ok(events)
    }

    fn mono_controls(&self, previous: Option<&Self>) -> EventBatch {
        let mono = self.voice;
        let old = previous.map(|track| track.voice);
        let mut events = EventBatch::new();
        if old.is_none_or(|v| v.waveform != mono.waveform) {
            push_control(&mut events, MonoMessage::Waveform(mono.mono_waveform().0));
        }
        if old.is_none_or(|v| v.cutoff_step != mono.cutoff_step) {
            push_control(&mut events, MonoMessage::CutoffHz(mono.cutoff_hz()));
        }
        if previous.is_none_or(|p| p.voice_envelope != self.voice_envelope) {
            push_control(
                &mut events,
                MonoMessage::VcaEnvelope(self.voice_envelope.adsr()),
            );
        }
        let filter = self.synth_controls();
        let old_filter = previous.map_or(SynthControls::INITIAL, Self::synth_controls);
        if old_filter.envelope != filter.envelope {
            push_control(
                &mut events,
                MonoMessage::FilterEnvelope(filter.envelope.adsr()),
            );
        }
        if old_filter.source != filter.source {
            push_control(
                &mut events,
                MonoMessage::FilterEnvelopeSource(filter.source),
            );
        }
        if old_filter.depth != filter.depth {
            push_control(&mut events, MonoMessage::FilterEnvelopeDepth(filter.depth));
        }
        if old_filter.shape != filter.shape {
            push_control(&mut events, MonoMessage::OscillatorShape(filter.shape));
        }
        if old_filter.pwm_rate != filter.pwm_rate {
            push_control(&mut events, MonoMessage::PwmRate(filter.pwm_rate));
        }
        events
    }

    fn saw_controls(&self, previous: Option<&Self>) -> EventBatch {
        let mut events = EventBatch::new();
        let mut changed = |differs: bool, message: SawMessage| {
            if differs {
                push_control(&mut events, message);
            }
        };
        changed(
            previous.is_none_or(|p| p.voice.cutoff_step != self.voice.cutoff_step),
            SawMessage::CutoffHz(self.voice.cutoff_hz()),
        );
        changed(
            previous.is_none_or(|p| p.saw.resonance != self.saw.resonance),
            SawMessage::Resonance(self.saw.resonance),
        );
        changed(
            previous.is_none_or(|p| p.saw.detune != self.saw.detune),
            SawMessage::Detune(self.saw.detune),
        );
        changed(
            previous.is_none_or(|p| p.saw.mix != self.saw.mix),
            SawMessage::Mix(self.saw.mix),
        );
        changed(
            previous.is_none_or(|p| p.voice_envelope != self.voice_envelope),
            SawMessage::AmpEnvelope(self.voice_envelope.adsr()),
        );
        changed(
            previous.is_none_or(|p| p.saw.filter_envelope != self.saw.filter_envelope),
            SawMessage::FilterEnvelope(self.saw.filter_envelope.adsr()),
        );
        events
    }

    fn sampler_events(&self, previous: Option<&Self>) -> EventBatch {
        let mut events = EventBatch::new();
        if previous.is_none_or(|p| p.voice.waveform != self.voice.waveform) {
            push_control(
                &mut events,
                Message::Sampler(SampleMessage::Select(self.voice.waveform)),
            );
        }
        let program = self.sample_program();
        let old = previous.map(|p| p.sample_program());
        if old.is_none_or(|p| p.playback != program.playback) {
            push_control(
                &mut events,
                Message::Sampler(SampleMessage::Playback(program.playback)),
            );
        }
        if self.amen_slices() {
            let trims = self.sample_pads().trims;
            if previous.is_none_or(|p| !p.amen_slices() || p.sample_pads().trims != trims) {
                push_control(
                    &mut events,
                    Message::Sampler(SampleMessage::SliceTrims(trims)),
                );
            }
        }
        // A selection can return to a still-ringing clip. Refresh its live tone as well.
        if previous.is_none_or(|p| p.voice.waveform != self.voice.waveform)
            || old.is_none_or(|p| p.timbre != program.timbre)
        {
            push_control(
                &mut events,
                Message::Sampler(SampleMessage::Timbre(program.timbre)),
            );
        }
        self.poly_key_events(previous, &mut events);
        events
    }

    fn guitar_events(&self, previous: Option<&Self>) -> EventBatch {
        let mut events = EventBatch::new();
        let mode = self.guitar_mode();
        // A mode change replaces the strings. Reapply the wheel and program
        // before striking exactly the keys that are still down.
        let previous = previous.filter(|track| track.guitar_mode() == mode);
        let old = previous.map(Self::guitar);
        let (params, wheel) = self.guitar();
        if old.map(|p| p.0) != Some(params) {
            push_control(&mut events, Message::Guitar(GuitarMessage::Program(params)));
        }
        if previous.is_none() {
            push_control(&mut events, Message::GuitarMode(mode));
        }
        if old.map(|p| p.1) != Some(wheel) {
            let movement = match wheel {
                GuitarWheel::Mod(v) => GuitarMessage::Control(1, v),
                GuitarWheel::Pitch(v) => GuitarMessage::PitchBend(v),
            };
            push_control(&mut events, Message::Guitar(movement));
        }
        if mode == GuitarMode::Poly {
            self.poly_key_events(previous, &mut events);
        } else {
            self.mono_key_events(previous, &mut events);
        }
        events
    }

    fn monophonic_events(&self, previous: Option<&Self>) -> EventBatch {
        let mut events = self.mono_controls(previous);
        self.mono_key_events(previous, &mut events);
        events
    }

    fn mono_key_events(&self, previous: Option<&Self>, events: &mut EventBatch) {
        let part = self.assignment.part;
        let old = previous.map_or(Voice::INITIAL, |p| p.voice);
        let before = old.sounding();
        let next = self.voice.sounding();
        let legato = self.voice.gate.legato_from(old.gate);
        if let Some(last) = before.filter(|_| !legato) {
            push_control(events, part.note_off(last.number));
        }
        if let Some(note) = next.filter(|_| !legato || next != before) {
            push_control(events, part.note_on(note, legato));
        }
    }

    pub(super) fn wave_program(&self) -> WaveProgram {
        match &self.bank {
            Bank::Wave(bank) => bank.programs[usize::from(self.voice.waveform)],
            _ => WaveProgram::new(Scan::RESONANT),
        }
    }

    fn wave_events(&self, previous: Option<&Self>) -> EventBatch {
        let mut events = EventBatch::new();
        let bank = self.voice.waveform;
        let program = self.wave_program();
        let old_program = previous.map(|p| p.wave_program());
        if previous.is_none_or(|p| p.voice.waveform != bank) {
            push_control(&mut events, WaveMessage::Bank(bank));
        }
        if old_program.is_none_or(|p| p.scan != program.scan) {
            push_control(&mut events, WaveMessage::Scan(program.scan));
        }
        if old_program.is_none_or(|p| p.position_envelope != program.position_envelope) {
            push_control(
                &mut events,
                WaveMessage::PositionEnvelope(program.position_envelope.adsr()),
            );
        }
        if previous.is_none_or(|p| p.voice_envelope != self.voice_envelope) {
            push_control(
                &mut events,
                WaveMessage::Envelope(self.voice_envelope.adsr()),
            );
        }
        self.poly_events(previous, &mut events);
        events
    }

    fn poly_events(&self, previous: Option<&Self>, events: &mut EventBatch) {
        let mode = self.polyphony.mode;
        if previous.map_or(VoiceMode::Poly, |p| p.polyphony.mode) != mode {
            let msg = match self.assignment.part {
                Part::Fm => Message::Fm(FmMessage::VoiceMode(mode)),
                Part::Hoover => Message::Hoover(HooverMessage::VoiceMode(mode)),
                Part::Wavetable => Message::Wavetable(WaveMessage::VoiceMode(mode)),
                Part::Supersaw => Message::Supersaw(SawMessage::VoiceMode(mode)),
                _ => unreachable!("polyphonic instrument"),
            };
            push_control(events, msg);
        }
        self.poly_key_events(previous, events);
    }

    fn poly_key_events(&self, previous: Option<&Self>, events: &mut EventBatch) {
        let old_keys = previous.map_or([PolyKey::EMPTY; POLYPHONY], |p| p.poly_keys);
        let old_transpose = previous.map_or(0, Self::key_transpose);
        let now_transpose = self.key_transpose();
        let sounding = |key: PolyKey, semitones| key.note.map(|note| transpose(note, semitones));
        let same = |left: PolyKey, right: PolyKey| {
            left.strike == right.strike
                && sounding(left, old_transpose) == sounding(right, now_transpose)
        };
        // Two physical keys can hold the same pitch across an octave change.
        // Release it only when its last key goes up.
        for &old in &old_keys {
            if let Some(note) = sounding(old, old_transpose)
                && !self.poly_keys.iter().any(|&new| {
                    sounding(new, now_transpose).is_some_and(|held| held.number == note.number)
                })
            {
                push_control(events, self.assignment.part.note_off(note.number));
            }
        }
        // A fifth pad can hide an older held one-shot. Uncovering it isn't a new hit.
        let last_strike = previous
            .filter(|p| {
                self.assignment.part == Part::Sampler
                    && matches!(
                        self.sample_program().playback.mode,
                        wavegraph_sampler::PlaybackMode::OneShot
                            | wavegraph_sampler::PlaybackMode::Slice
                    )
                    && p.voice.gate.note.is_some()
            })
            .map(|p| p.voice.gate.phrase);
        // Apply simultaneous strikes oldest first so the newest velocity wins.
        for &new in self.poly_keys.iter().rev() {
            if let Some(note) = sounding(new, now_transpose)
                && last_strike
                    .is_none_or(|last| (1..(1 << 31)).contains(&new.strike.wrapping_sub(last)))
                && !old_keys.iter().any(|&old| same(old, new))
            {
                push_control(events, self.assignment.part.note_on(note, false));
            }
        }
    }
}

// Instruments, mixer and global effects share one message vocabulary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Message {
    Mono(MonoMessage),
    Supersaw(SawMessage),
    Fm(FmMessage),
    Hoover(HooverMessage),
    Guitar(GuitarMessage),
    GuitarMode(GuitarMode),
    Wavetable(WaveMessage),
    Sampler(SampleMessage),
    Recording(Option<crate::clipboard::Take>),
    Tape(crate::clipboard::Playback),
    WaveFrame(u16),
    Bass(BassMessage),
    BassCycle,
    Mixer(MixerMessage),
    Fx(FxMessage),
    Assign(Assignment),
    Drum(DrumMessage),
    DrumLamps([DrumLamp; 6]),
    Insert(Channel, Part),
    ChannelInserts(Channel, [Insert; INSERT_SLOTS]),
    InspectBeat(BeatEffect, Channel),
    BeatFlanger(Channel, FlangerControls, wavegraph_lfo::PhaseControl),
    BeatFilter(Channel, FilterSettings),
    FilterClock(wavegraph_lfo::PhaseControl, bool),
    BeatSlicer(
        Channel,
        SlicerControls,
        StepPattern,
        wavegraph_lfo::PhaseControl,
    ),
    Master(MasterControls),
    ParallelBass(bool),
    AcidSends([u8; CHANNELS], u16),
    HooverLevels([u8; CHANNELS]),
    GainReduction(u8),
    Cue(Cue),
}

impl From<MonoMessage> for Message {
    fn from(value: MonoMessage) -> Self {
        Self::Mono(value)
    }
}
impl From<WaveMessage> for Message {
    fn from(value: WaveMessage) -> Self {
        Self::Wavetable(value)
    }
}
impl From<HooverMessage> for Message {
    fn from(value: HooverMessage) -> Self {
        Self::Hoover(value)
    }
}
impl From<FmMessage> for Message {
    fn from(value: FmMessage) -> Self {
        Self::Fm(value)
    }
}
impl From<SawMessage> for Message {
    fn from(value: SawMessage) -> Self {
        Self::Supersaw(value)
    }
}
impl From<BassMessage> for Message {
    fn from(value: BassMessage) -> Self {
        Self::Bass(value)
    }
}
impl From<MixerMessage> for Message {
    fn from(value: MixerMessage) -> Self {
        Self::Mixer(value)
    }
}
impl From<FxMessage> for Message {
    fn from(value: FxMessage) -> Self {
        Self::Fx(value)
    }
}

pub(super) fn at(message: impl Into<Message>) -> Event<Message> {
    Event {
        frame: 0,
        port: 0,
        message: message.into(),
    }
}

#[track_caller]
pub(super) fn push_control(
    batch: &mut heapless::vec::VecView<Event<Message>>,
    message: impl Into<Message>,
) {
    push_event(batch, at(message));
}

// Share the capacity check and event copy across instrument message types and queue sizes.
#[track_caller]
#[inline(never)]
fn push_event(batch: &mut heapless::vec::VecView<Event<Message>>, event: Event<Message>) {
    assert!(batch.push(event).is_ok(), "control batch capacity");
}

// Eight synth controls plus four releases and four strikes. A fresh
// assignment adds one event but has no old keys to release.
const MAX_EVENTS: usize = 16;
pub(super) type EventBatch = Vec<Event<Message>, MAX_EVENTS>;
// The 909 accepts nine MIDI pitches across six voices. Clip strikes on alternate
// pitches can coincide with overdubs on the other voices, a full live burst,
// and frame-zero assignment or release events. Storage is off the IRQ stack.
const MAX_ROUTED_EVENTS: usize = 32 + 8 + 9 + 2 + 1; // Optional recording replacement.
pub(super) type RoutedEvents = Vec<Event<Message>, MAX_ROUTED_EVENTS>;

// Only the assigned engine occupies mutable storage on each channel.
#[allow(
    clippy::large_enum_variant,
    reason = "All engines use inline storage on the FM-1"
)]
enum Player<'a> {
    Empty,
    Mono(Monosynth<'a>),
    Polysynth(Polysynth<'a>),
    Supersaw(Supersaw<'a>),
    Fm(Fm<'a>),
    Hoover(Hoover<'a>),
    Guitar,
    Wavetable(Wavetable<'a, &'a Tuning, u32>),
    Sampler(PitchedSampler<'a>),
    Bass(Tb303),
    Drums(DrumMachine),
}

pub(super) type Lead = wavegraph_guitar::GuitarVoices<1>;

// Each channel has one permanent slot in stage SRAM. The two layouts
// occupy that same slot, so a chord never borrows another strip's voice.
#[allow(
    clippy::large_enum_variant,
    reason = "The FM-1 reserves one fixed SRAM slot per strip."
)]
pub(super) enum GuitarPlayer {
    Empty,
    Slide(Lead),
    Poly(wavegraph_guitar::CompactGuitar),
}

impl GuitarPlayer {
    // Keep the constructors in separate frames. Inlining both into this
    // dispatch reserves space for both sets of strings on CPU1's stack.
    #[inline(never)]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The hardware sample rate rounds to 44118 Hz. Host fixtures can run below 8 kHz."
    )]
    fn select(&mut self, mode: GuitarMode, rate: f32) {
        let hz = (rate + 0.5).max(8000.) as u32;
        match mode {
            GuitarMode::Slide => self.select_slide(hz),
            GuitarMode::Poly => self.select_poly(hz),
        }
    }

    #[inline(never)]
    fn select_slide(&mut self, hz: u32) {
        *self = Self::Slide(Lead::new(hz).expect("audio clock"));
    }

    #[inline(never)]
    fn select_poly(&mut self, hz: u32) {
        *self = Self::Poly(wavegraph_guitar::CompactGuitar::new(hz).expect("audio clock"));
        if let Self::Poly(bank) = self {
            // Four independent notes roughly double RMS level. Reserve
            // 6 dB before conversion to Q23, including release tails.
            bank.set_output_gain(0.5);
        }
    }
}

pub(super) struct Node<'a> {
    guitar: &'a mut GuitarPlayer,
    kernels: crate::simd::Kernels,
    tuning: &'a Tuning,
    drums: &'a DrumKits,
    sample_rate: f32,
    player: Player<'a>,
    bass_tone: crate::bass::space::Tone,
    parallel_bass: bool,
}

impl<'a> Node<'a> {
    pub(super) fn new(
        tuning: &'a Tuning,
        drums: &'a DrumKits,
        sample_rate: f32,
        kernels: crate::simd::Kernels,
        guitar: &'a mut GuitarPlayer,
    ) -> Self {
        Self {
            guitar,
            kernels,
            tuning,
            drums,
            sample_rate,
            player: Player::Empty,
            bass_tone: crate::bass::space::Tone::new(sample_rate),
            parallel_bass: false,
        }
    }

    #[cold]
    #[inline(never)]
    fn assign(&mut self, part: Part) {
        self.parallel_bass = false;
        // These voice banks each need a different construction workspace.
        // Dispatch before reserving the scratch frame for the other engines.
        match part {
            Part::Polysynth => self.assign_polysynth(),
            Part::Supersaw => self.assign_supersaw(),
            _ => self.assign_other(part),
        }
    }

    #[inline(never)]
    fn assign_other(&mut self, part: Part) {
        self.player = match part {
            Part::Mono => Player::Mono(Monosynth::new(self.tuning).with_idle_suspension()),
            Part::Wavetable => Player::Wavetable(
                Wavetable::from_delta_banks(self.tuning, &crate::assets::WAVETABLES)
                    .expect("factory bank catalog"),
            ),
            Part::Fm => Player::Fm(Fm::new(self.tuning)),
            Part::Hoover => Player::Hoover(Hoover::new(self.tuning)),
            Part::Guitar => Player::Guitar,
            Part::Sampler => Player::Sampler(
                PitchedSampler::at_sample_rate(&crate::assets::samples().clips, self.sample_rate)
                    .expect("factory sample bank and audio clock"),
            ),
            // Reserve headroom before the resonant signal is converted to Q23.
            Part::Bass => Player::Bass(
                Tb303::new(self.sample_rate)
                    .with_compact_ladder()
                    .with_output_gain(0.0625)
                    .with_idle_suspension(),
            ),
            part @ (Part::Tr909 | Part::Tr808) => Player::Drums(self.drums.assign(part)),
            Part::Polysynth | Part::Supersaw => unreachable!("voice bank has its own constructor"),
        };
    }

    #[inline(never)]
    fn assign_polysynth(&mut self) {
        self.player = Player::Polysynth(Polysynth::new_with_idle_suspension(self.tuning));
    }

    #[inline(never)]
    fn assign_supersaw(&mut self) {
        self.player = Player::Supersaw(self.kernels.supersaw(self.tuning));
    }
}

impl Process<Message, I24> for Node<'_> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal, Port::Signal, Port::Message]
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        if let Some(Event {
            message: Message::Assign(assignment),
            ..
        }) = cx.events.first()
        {
            self.assign(assignment.part);
        }
        // Mode changes are block-boundary panel edits. Install the new
        // bank before dispatching its program, wheel, and gates.
        if matches!(self.player, Player::Guitar) {
            for event in cx.events.iter().rev() {
                if let Message::GuitarMode(mode) = event.message {
                    self.guitar.select(mode, self.sample_rate);
                    break;
                }
            }
        }
        self.render(cx);
    }
}

impl Node<'_> {
    // Event translation needs its own scratch frame. Keep it off the DSP stack
    // until any instrument constructor above has returned.
    #[inline(never)]
    fn render(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        if let Player::Drums(node) = &mut self.player {
            return node.process(cx);
        }
        let (signal, auxiliary) = cx.outputs.split_at_mut(1);
        if let Player::Bass(node) = &mut self.player {
            for event in cx.events {
                if let Message::ParallelBass(enabled) = event.message {
                    self.parallel_bass = enabled;
                    self.bass_tone.reset();
                }
            }
            let mut events = Vec::new();
            unpack_events(&mut events, cx.events, |m| match m {
                Message::Bass(message) => Some(message),
                _ => None,
            });
            if self.parallel_bass {
                node.process_with_clean_tap(signal[0], auxiliary[0], &events);
                self.bass_tone
                    .mix(signal[0], auxiliary[0], node.overdrive());
            } else {
                auxiliary[0].fill(I24::default());
                node.process(&mut ProcessContext {
                    frames: cx.frames,
                    inputs: &[],
                    outputs: signal,
                    events: &events,
                    emit: &mut Err,
                });
            }
            if let Some(frame) = node.last_cycle_start() {
                let _ = (cx.emit)(Event {
                    frame,
                    port: 2,
                    message: Message::BassCycle,
                });
            }
            return;
        }
        if let Player::Hoover(node) = &mut self.player {
            let mut events = Vec::new();
            unpack_events(&mut events, cx.events, |m| match m {
                Message::Hoover(message) => Some(message),
                _ => None,
            });
            node.process_mid_side(signal[0], auxiliary[0], &events);
            return;
        }
        auxiliary[0].fill(I24::default());
        let cx = &mut ProcessContext {
            frames: cx.frames,
            inputs: cx.inputs,
            outputs: signal,
            events: cx.events,
            emit: cx.emit,
        };
        match &mut self.player {
            Player::Empty => cx.outputs[0].fill(I24::default()),
            Player::Mono(node) => dispatch(node, cx, synth_message),
            Player::Polysynth(node) => dispatch(node, cx, synth_message),
            Player::Fm(node) => dispatch(node, cx, |m| match m {
                Message::Fm(m) => Some(m),
                _ => None,
            }),
            Player::Sampler(node) => {
                for event in cx.events {
                    if let Message::Recording(take) = event.message {
                        node.replace_recording(take.map(crate::clipboard::Take::clip));
                    }
                }
                dispatch(node, cx, |m| match m {
                    Message::Sampler(message) => Some(message),
                    _ => None,
                });
            }
            Player::Supersaw(node) => dispatch(node, cx, |m| match m {
                Message::Supersaw(m) => Some(m),
                _ => None,
            }),
            Player::Wavetable(node) => {
                dispatch(node, cx, |m| match m {
                    Message::Wavetable(m) => Some(m),
                    _ => None,
                });
                if let Some(last) = cx.frames.checked_sub(1) {
                    let _ = (cx.emit)(Event {
                        frame: last,
                        port: 2,
                        message: Message::WaveFrame(node.frame_position()),
                    });
                }
            }
            Player::Guitar => {
                let unpack = |m| match m {
                    Message::Guitar(m) => Some(m),
                    _ => None,
                };
                match self.guitar {
                    GuitarPlayer::Slide(bank) => dispatch(bank, cx, unpack),
                    GuitarPlayer::Poly(bank) => dispatch(bank, cx, unpack),
                    GuitarPlayer::Empty => unreachable!("Guitar assignment installs a mode"),
                }
            }
            Player::Bass(_) | Player::Drums(_) | Player::Hoover(_) => {
                unreachable!("source rendered both outlets")
            }
        }
    }
}

/// One dry sum and two independent, post-fader sends.
pub(super) struct FxMixer(pub(super) ChannelMixer<4, 3>);

impl Process<Message, I24> for FxMixer {
    fn inlets(&self) -> &[Port] {
        self.0.inlets()
    }

    fn outlets(&self) -> &[Port] {
        self.0.outlets()
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        dispatch(&mut self.0, cx, |m| match m {
            Message::Mixer(m) => Some(m),
            _ => None,
        });
        if let Some(tape) = cx.events.iter().find_map(|e| match e.message {
            Message::Tape(tape) => Some(tape),
            _ => None,
        }) {
            tape.mix(cx.outputs[0]);
        }
    }
}

/// Restore dry headroom and process both wet returns in the final mix.
pub(super) struct Master<'a> {
    kernels: crate::simd::Kernels,
    pub(super) bus: MasterBus,
    pub(super) space: crate::bass::space::Space<'a>,
    levels: [u8; CHANNELS],
    hoover_side: bool,
}

impl<'a> Master<'a> {
    pub(super) fn new(
        rate: u32,
        echo: &'a mut [i16],
        plate: &'a mut [f32],
        kernels: crate::simd::Kernels,
    ) -> Self {
        Self {
            kernels,
            bus: MasterBus::new(rate).expect("master clock"),
            space: crate::bass::space::Space::new(rate, echo, plate).expect("acid return storage"),
            levels: [0; CHANNELS],
            hoover_side: false,
        }
    }
}

impl Process<Message, I24> for Master<'_> {
    fn inlets(&self) -> &[Port] {
        &[Port::Signal; 8]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal, Port::Signal, Port::Message]
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Dry, two returns and the cue sum to at most eleven Q23 rails"
    )]
    // SAFETY: FM-1 startup copies the stereo return mixer into executable SRAM.
    #[cfg_attr(
        target_os = "none",
        unsafe(link_section = ".data.wavegraph_audio"),
        inline(never)
    )]
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        // The firmware publishes all rack edits and the splash cue at frame zero.
        let mut cue = Cue::EMPTY;
        for event in cx.events {
            match event.message {
                Message::Master(control) => self.bus.edit(control),
                Message::AcidSends(levels, tempo) => {
                    self.levels = levels;
                    self.space.set_tempo(tempo);
                }
                Message::HooverLevels(levels) => self.hoover_side = levels != [0; CHANNELS],
                Message::Cue(samples) => cue = samples,
                _ => (),
            }
        }
        if cx.frames == 0 {
            return;
        }
        let mut mix = cx.inputs[0].iter().zip(cx.inputs[1]).zip(cx.inputs[2]).map(
            |((dry, reverb), delay)| (dry.inner() << DRY_HEADROOM) + reverb.inner() + delay.inner(),
        );
        let (left, right) = cx.outputs.split_at_mut(1);
        let left = &mut *left[0];
        let right = &mut *right[0];
        let taps: Vec<_, CHANNELS> = self
            .levels
            .iter()
            .zip(&cx.inputs[3..])
            .filter(|(level, _)| **level != 0)
            .map(|(&level, signal)| (f32::from(level) / 128.0, *signal))
            .collect();
        let side = self
            .hoover_side
            .then(|| cx.inputs[7])
            .filter(|s| s.iter().any(|v| v.inner() != 0));
        let acid = !taps.is_empty() || self.space.ringing();
        if !acid && side.is_none() {
            let (intro, rest) = left.split_at_mut(cue.len.min(left.len()));
            for ((out, sum), sample) in intro.iter_mut().zip(&mut mix).zip(cue.samples()) {
                *out = self.bus.process_sample(sum + (i32::from(sample) << 8));
            }
            if mix.clone().all(|sum| sum == 0) {
                self.bus.process_silence(rest);
            } else {
                for (out, sum) in rest.iter_mut().zip(mix) {
                    *out = self.bus.process_sample(sum);
                }
            }
            right.copy_from_slice(left);
        } else {
            use crate::bass::space::CHUNK;
            let mut intro = cue.samples();

            for (block, (l, r)) in left
                .chunks_mut(CHUNK)
                .zip(right.chunks_mut(CHUNK))
                .enumerate()
            {
                let mut wet = [[0; 2]; CHUNK];
                let wet = &mut wet[..l.len()];
                let start = block * CHUNK;
                if acid {
                    let mut send = [0.0; CHUNK];
                    let send = &mut send[..l.len()];
                    for (gain, signal) in &taps {
                        #[allow(clippy::cast_precision_loss)]
                        for (out, sample) in send.iter_mut().zip(&signal[block * CHUNK..]) {
                            *out += gain * sample.inner() as f32;
                        }
                    }
                    self.space.render(send, wet);
                }
                if let Some(side) = side {
                    self.kernels.add_side::<DRY_HEADROOM>(wet, &side[start..]);
                }
                let frames = l.iter_mut().zip(r).zip(wet.iter()).zip(&mut mix);
                for (((left, right), &[wet_l, wet_r]), mut center) in frames {
                    if let Some(sample) = intro.next() {
                        center += i32::from(sample) << 8;
                    }
                    [*left, *right] = self.bus.process_stereo(center, wet_l, wet_r);
                }
            }
        }
        // One Q7 meter reading per block; the LCD converts it to dB.
        let reduction = ((1.0 - self.bus.dynamics_gain()) * 128.0 + 0.5) as u8;
        if let Some(frame) = cx.frames.checked_sub(1) {
            let _ = (cx.emit)(Event {
                frame,
                port: 2,
                message: Message::GainReduction(reduction),
            });
        }
    }
}

/// Adapt an effect processor to the firmware's message type.
pub(super) struct FxNode<T>(pub(super) T);

impl<T: Process<FxMessage, I24>> Process<Message, I24> for FxNode<T> {
    fn inlets(&self) -> &[Port] {
        self.0.inlets()
    }

    fn outlets(&self) -> &[Port] {
        self.0.outlets()
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        dispatch(&mut self.0, cx, |m| match m {
            Message::Fx(m) => Some(m),
            _ => None,
        });
    }
}

fn dispatch<M>(
    node: &mut impl Process<M, I24>,
    cx: &mut ProcessContext<'_, '_, Message, I24>,
    unpack: impl Fn(Message) -> Option<M>,
) {
    let mut events = Vec::new();
    unpack_events(&mut events, cx.events, unpack);
    node.process(&mut ProcessContext {
        frames: cx.frames,
        inputs: cx.inputs,
        outputs: cx.outputs,
        events: &events,
        emit: &mut |e| Err(e), // The instrument nodes have only a signal outlet.
    });
}

fn synth_message(message: Message) -> Option<MonoMessage> {
    match message {
        Message::Mono(message) => Some(message),
        _ => None,
    }
}

// Fill the caller's event buffer in place. Returning a heapless Vec by
// value can copy all 32 slots even on a block with no incoming events.
fn unpack_events<M>(
    out: &mut Vec<Event<M>, 32>,
    events: &[Event<Message>],
    unpack: impl Fn(Message) -> Option<M>,
) {
    out.extend(events.iter().filter_map(|e| {
        unpack(e.message).map(|message| Event {
            frame: e.frame,
            port: e.port,
            message,
        })
    }));
}

/// The contiguous, post-insert signals immediately upstream of the faders.
pub(super) const STRIP_BUS: usize = 8;
pub(super) const DRY_HEADROOM: u8 = 3;
// An optional observation outlet shares the former render-slot scope storage.
pub(super) const SCOPE_BUS: usize = 13;
const REVERB_RETURN: usize = 17;
const DELAY_RETURN: usize = 18;
mod budget;
pub(super) use budget::BUS_COUNT;
#[cfg(test)]
use budget::MASTER_BUS;

/// An isolated post-insert strip, or the live faders plus shared effects.
/// Reconstruct the dry sum from the strips so the tape return cannot feed back.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Each Q23 by Q7 gain fits i32, as do four post-fader signals and both returns."
)]
fn tape_input<const N: usize>(
    buses: &[[I24; N]; BUS_COUNT],
    mixer: Mixer,
    source: Channel,
    mix: bool,
) -> impl ExactSizeIterator<Item = I24> + '_ {
    let strips = &buses[STRIP_BUS..][..CHANNELS];
    let levels = mixer.0.map(|s| i32::from(s.output_level()));
    (0..N).map(move |frame| {
        if !mix {
            return strips[source.index()][frame];
        }
        let dry = strips
            .iter()
            .zip(levels)
            .map(|(s, gain)| (s[frame].inner() * gain) >> 7)
            .sum::<i32>();
        let live = ((dry >> DRY_HEADROOM) << DRY_HEADROOM)
            + buses[REVERB_RETURN][frame].inner()
            + buses[DELAY_RETURN][frame].inner();
        I24::from_pcm_i32(live)
    })
}

fn master_channels<const N: usize>(
    buses: &[[I24; N]; BUS_COUNT],
    half_gain: bool,
) -> [&[I24; N]; 2] {
    let [left, right] = routing(half_gain).outputs;
    [&buses[usize::from(left)], &buses[usize::from(right)]]
}

// Both the DAC and the USB FIFO take right-aligned Q23 words. Borrow them
// directly, since converting to full-scale PCM32 would shift them left by eight.
#[inline]
fn q23_plane<const N: usize>(plane: &[I24; N]) -> &[i32; N] {
    I24::as_i32_slice(plane)
        .try_into()
        .expect("a Q23 view preserves the plane length")
}

// CPU0 reads these planes on every DAC half while CPU1 also needs the flash cache.
#[cfg_attr(
    target_os = "none",
    unsafe(link_section = ".data.wavegraph_audio"),
    inline(never)
)]
pub(super) fn write_master<const N: usize>(
    buses: &[[I24; N]; BUS_COUNT],
    half_gain: bool,
    out: &mut [[i32; 2]; N],
) {
    let [left, right] = master_channels(buses, half_gain);
    fm1_audio::copy_stereo(out, q23_plane(left), q23_plane(right));
}

/// Offer one frame to the USB FIFO. If accepted, retain the remaining stereo
/// frames on CPU0 so it can release the graph buses before publishing them.
#[cfg(any(all(target_os = "none", feature = "qualified-usb"), test))]
pub(super) fn stage_capture<'a, const N: usize>(
    buses: &[[I24; N]; BUS_COUNT],
    half_gain: bool,
    staging: &'a mut [[i32; 2]; N],
    write_first: impl FnOnce(&[[i32; 2]]) -> usize,
) -> &'a [[i32; 2]] {
    let [left, right] = master_channels(buses, half_gain);
    fm1_audio::stage_capture(staging, q23_plane(left), q23_plane(right), write_first)
}

impl Channel {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The four channel indices are 0 through 3."
    )]
    fn scope_bus(self, view: View) -> usize {
        match view {
            View::BeatFx(BeatEffect::Echo) => DELAY_RETURN,
            View::BeatFx(BeatEffect::Filter | BeatEffect::Flanger) => SCOPE_BUS,
            View::Fx | View::BeatFx(BeatEffect::Slicer) => STRIP_BUS + self.index(),
            _ => self.source_bus(),
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Three times signed Q23 fits in i32."
    )]
    fn scope_gain(part: Part, view: View, s: I24) -> i32 {
        // The isolated wet return is quieter than the strip. Fixed gains show the tail decaying.
        if let View::BeatFx(effect) = view {
            return if effect == BeatEffect::Echo {
                s.inner()
            } else {
                s.inner() >> 3
            };
        }
        match part {
            Part::Tr909 => s.inner() >> 4,
            Part::Tr808 => s.inner() >> 3,
            Part::Sampler => s.inner() >> 2,
            Part::Bass | Part::Wavetable if view == View::Fx => s.inner() >> 3,
            Part::Supersaw => (s.inner() * 3) >> 3,
            _ => s.inner(),
        }
    }

    pub(super) fn capture_scope<const N: usize>(
        self,
        part: Part,
        view: View,
        buses: &mut [[I24; N]; BUS_COUNT],
    ) {
        let bus = self.scope_bus(view);
        for i in 0..N {
            buses[SCOPE_BUS][i] = I24::new_unchecked(Self::scope_gain(part, view, buses[bus][i]));
        }
    }

    #[cfg(test)]
    fn scope_samples<const N: usize>(
        self,
        part: Part,
        view: View,
        buses: &[[I24; N]; BUS_COUNT],
    ) -> [i32; N] {
        buses[self.scope_bus(view)].map(|s| Self::scope_gain(part, view, s))
    }
}

type Plan = Program<'static, { budget::OPS }, { budget::PORTS }>;
pub(super) type AudioProcess<'a> = dyn Process<Message, I24> + Send + 'a;
pub(super) struct Programs([Plan; 2]);

pub(super) struct RackRoute {
    pub(super) code: &'static [u8],
    pub(super) outputs: [u8; 2],
}

/// Audio playback, USB capture and remote discovery use the same compiled route.
pub(super) fn routing(half_gain: bool) -> &'static RackRoute {
    const OUTPUTS: [[u8; 2]; 2] = include!(concat!(env!("OUT_DIR"), "/rack-outputs.rs"));
    const FULL: RackRoute = RackRoute {
        code: include_bytes!(concat!(env!("OUT_DIR"), "/rack-full.wgb")),
        outputs: OUTPUTS[0],
    };
    const HALF: RackRoute = RackRoute {
        code: include_bytes!(concat!(env!("OUT_DIR"), "/rack-half.wgb")),
        outputs: OUTPUTS[1],
    };
    if half_gain { &HALF } else { &FULL }
}

impl Programs {
    pub(super) fn decode() -> Result<Self, Error> {
        let load = |route: &'static RackRoute| {
            let plan = Plan::load(route.code, &route.outputs)?;
            if plan.buses() > BUS_COUNT {
                return Err(Error::Buffers);
            }
            Ok(plan)
        };
        Ok(Self([load(routing(false))?, load(routing(true))?]))
    }

    pub(super) fn bind<'a>(
        &'a self,
        nodes: &'a mut [&'a mut AudioProcess<'a>],
        events: &'a mut [RoutedEvents; CHANNELS],
        rate: (u32, u32),
        kernels: crate::simd::Kernels,
    ) -> Result<Instrument<'a>, Error> {
        #[allow(
            clippy::cast_precision_loss,
            reason = "Single precision is sufficient for the modulation clock."
        )]
        let lfo =
            wavegraph_lfo::Lfo::new(rate.0 as f32 / rate.1 as f32).expect("audio sample clock");
        Ok(Instrument {
            kernels,
            lfos: [lfo; CHANNELS],
            offsets: [None; CHANNELS],
            recorder: crate::clipboard::Recorder::new(rate),
            recording_request: crate::clipboard::Request::INITIAL,
            inspect_beat: None,
            previous_take: None,
            programs: self,
            patch: self.0[0].bind_nodes(nodes)?,
            half_gain: false,
            mixer: Mixer::DRY,
            previous_mixer: None,
            beat_steps: [StepPattern::ALL; CHANNELS],
            slicer_steps: [StepPattern::FIRST_HALF; CHANNELS],
            beat_phase: wavegraph_lfo::Phase::default(),
            beat_rate: rate
                .0
                .saturating_add(rate.1 / 2)
                .checked_div(rate.1)
                .expect("audio sample clock"),
            echo_gates: 0xf,
            previous_bpm: 0,
            acid_levels: [0; CHANNELS],
            hoover_levels: [0; CHANNELS],
            shape_offsets: [0; CHANNELS],
            fx: Fx::INITIAL,
            cue: Cue::EMPTY,
            previous_fx: None,
            transport: Transport::INITIAL,
            sequences: Sequencer::INITIAL.enabled,
            player: PatternPlayer::new(rate),
            arps: core::array::from_fn(|_| {
                NoteLane::new(rate.0, rate.1).expect("FM-1 audio clock")
            }),
            events,
            position: None,
            drums: [[DrumLamp::Off; 6]; CHANNELS],
            wave_frames: [0; CHANNELS],
            bass_cycles: [None; CHANNELS],
            reduction: 0,
            previous: None,
            gap_events: false,
        })
    }
}

pub(super) struct Instrument<'a> {
    kernels: crate::simd::Kernels,
    pub(super) recorder: crate::clipboard::Recorder,
    pub(super) recording_request: crate::clipboard::Request,
    previous_take: Option<crate::clipboard::Take>,
    pub(super) inspect_beat: Option<(BeatEffect, Channel)>,
    programs: &'a Programs,
    patch: Patch<'a, 'a, Message, I24, { budget::PORTS }, AudioProcess<'a>>,
    pub(super) half_gain: bool,
    mixer: Mixer,
    previous_mixer: Option<Mixer>,
    pub(super) beat_steps: [StepPattern; CHANNELS],
    pub(super) slicer_steps: [StepPattern; CHANNELS],
    pub(super) beat_phase: wavegraph_lfo::Phase,
    beat_rate: u32,
    echo_gates: u8,
    previous_bpm: u16,
    acid_levels: [u8; CHANNELS],
    hoover_levels: [u8; CHANNELS],
    shape_offsets: [u8; CHANNELS],
    fx: Fx,
    pub(super) cue: Cue,
    previous_fx: Option<Fx>,
    pub(super) transport: Transport,
    pub(super) sequences: [bool; CHANNELS],
    player: PatternPlayer,
    lfos: [wavegraph_lfo::Lfo; CHANNELS],
    offsets: [Option<ParameterOffset>; CHANNELS],
    arps: [NoteLane<Assignment>; CHANNELS],
    events: &'a mut [RoutedEvents; CHANNELS],
    pub(super) position: Option<Position>,
    pub(super) drums: [[DrumLamp; 6]; CHANNELS],
    pub(super) wave_frames: [u16; CHANNELS],
    pub(super) bass_cycles: [Option<usize>; CHANNELS],
    pub(super) reduction: u8,
    previous: Option<[Track; CHANNELS]>,
    gap_events: bool,
}

impl Instrument<'_> {
    pub(super) fn sync_chord(
        &mut self,
        channel: Channel,
        track: &Track,
        chord: &wavegraph_arp::Chord,
    ) {
        let i = channel.index();
        if track.arp_chord_changed(self.previous.as_ref().map(|last| &last[i])) {
            self.arps[i].chord.clone_from(chord);
        }
    }

    pub(super) fn arp_note(&self, channel: Channel) -> Option<u8> {
        self.arps[channel.index()].sounding()
    }

    /// Last rendered sixteenth of the shared Beat FX cycle, even with transport stopped.
    pub(super) fn beat_step(&self) -> u8 {
        Slicer::step_at(
            self.beat_phase
                .position()
                .wrapping_sub(self.beat_phase.increment()),
        )
    }

    #[cfg(target_os = "none")]
    pub(super) fn mixer(&self) -> Mixer {
        self.mixer
    }

    pub(super) fn set_mixer(&mut self, mixer: Mixer) {
        self.mixer = mixer;
    }

    pub(super) fn set_fx(&mut self, fx: Fx) {
        self.fx = fx;
    }

    pub(super) fn set_half_gain(&mut self, enabled: bool) -> Result<(), Error> {
        self.patch
            .replace(&self.programs.0[usize::from(enabled)], BUS_COUNT)?;
        self.half_gain = enabled;
        Ok(())
    }

    pub(super) fn bass_automation(&self, channel: Channel) -> Option<(Channel, Automation)> {
        self.player
            .automation(channel)
            .map(|controls| (channel, controls))
    }

    pub(super) fn banks(&self) -> [BankPosition; CHANNELS] {
        self.player.banks()
    }

    pub(super) fn select_patterns(&mut self, slots: [Slot; CHANNELS]) {
        self.player.requested = slots;
    }

    #[cfg(target_os = "none")]
    pub(super) fn set_jam(&mut self, jam: crate::sequencer::song::Jam) {
        self.player.jam = jam;
    }

    #[cfg(target_os = "none")]
    pub(super) fn song_progress(&self) -> crate::sequencer::song::Progress {
        self.player.song_progress()
    }

    /// Advance the clip and arp clocks without rendering inaudible DSP blocks.
    /// Parking the clip lanes releases their old gates; re-enabling them in
    /// the next render chases the controllers at the new playhead.
    pub(super) fn skip_frames(
        &mut self,
        frames: usize,
        mut remember_cc: impl FnMut(Channel, u8, u8),
    ) -> Result<(), Error> {
        let Some(tracks) = &self.previous else {
            return Ok(());
        };
        if frames == 0 {
            return Ok(());
        }
        self.recorder.interrupt();
        self.beat_phase.advance(frames);
        for events in self.events.iter_mut() {
            events.clear();
        }
        self.player.render(
            frames,
            self.transport,
            tracks,
            [false; CHANNELS],
            |c, event| {
                // A held synth gate needs a release. Drum one-shots and FX tails
                // can resume from their current state when the DAC catches up.
                if !matches!(event.message, Message::Drum(DrumMessage::Stop)) {
                    self.events[c.index()]
                        .push(event)
                        .map_err(|_| Error::Capacity)?;
                }
                Ok(())
            },
            |c, event| {
                // Parking a lane releases slide and restores its panel controls.
                // Preserve those values even if STOP or mute prevents a later chase.
                if let MidiMessage::Control(cc, value) = event.message {
                    remember_cc(c, cc, value);
                }
            },
        )?;
        for (i, arp) in self.arps.iter_mut().enumerate() {
            let track = &tracks[i];
            if track.lfo.enabled {
                self.lfos[i].advance(frames);
            }
            if let Some((assignment, event)) =
                arp.skip(track.arp.config, self.transport.bpm, frames)
            {
                arp::route(assignment.part, event, &mut self.events[i], |_| {})?;
            }
        }
        self.gap_events = true;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn render<'b, const N: usize>(
        &mut self,
        tracks: [Track; CHANNELS],
        buses: &'b mut [[I24; N]; BUS_COUNT],
    ) -> Result<&'b [I24; N], Error> {
        self.render_with_midi(&tracks, true, buses, |_, _| ())
    }

    #[cfg(test)]
    pub(super) fn render_with_midi<'b, const N: usize>(
        &mut self,
        tracks: &[Track; CHANNELS],
        settings_changed: bool,
        buses: &'b mut [[I24; N]; BUS_COUNT],
        wire: impl FnMut(Channel, Event<MidiMessage>),
    ) -> Result<&'b [I24; N], Error> {
        let changes = settings_changed.then(|| self.changed_tracks(tracks));
        self.render_controlled::<N, true>(tracks, changes, buses, wire)
    }

    #[cfg(test)]
    fn changed_tracks(&self, tracks: &[Track; CHANNELS]) -> u8 {
        let mut mask = 0;
        for (i, track) in tracks.iter().enumerate() {
            if self.previous.as_ref().is_none_or(|last| last[i] != *track) {
                mask |= 1 << i;
            }
        }
        mask
    }

    // The uncached instantiation exists only in regression tests, where complete
    // PCM and MIDI traces are compared with the original per-block conversion.
    pub(super) fn render_controlled<'b, const N: usize, const CACHE_CONTROLS: bool>(
        &mut self,
        tracks: &[Track; CHANNELS],
        changes: Option<u8>,
        buses: &'b mut [[I24; N]; BUS_COUNT],
        mut wire: impl FnMut(Channel, Event<MidiMessage>),
    ) -> Result<&'b [I24; N], Error> {
        // Some(0) is a panel-only revision. The first job configures every strip.
        let settings_changed = changes.is_some();
        let changed_mask = changes.unwrap_or(0);
        let downbeat = self.transport.playing() && self.player.transport_changed(self.transport);
        // Per strip: assignment, slots, slicer and filter. Also flanger, filter clock, stereo faders and scope.
        let mut inserts = Vec::<_, { 4 * CHANNELS + 4 }>::new();
        if let Some((effect @ (BeatEffect::Flanger | BeatEffect::Filter), channel)) =
            self.inspect_beat
        {
            inserts
                .push(at(Message::InspectBeat(effect, channel)))
                .map_err(|_| Error::Capacity)?;
        }
        let clock = BeatClock {
            beats: self.fx.beats,
            bpm: self.transport.bpm,
        };
        if self.previous_bpm != clock.bpm
            || self.previous_fx.is_none_or(|fx| fx.beats != clock.beats)
        {
            self.beat_phase.control(clock.lfo(self.beat_rate, None));
        }
        if let Some(position) = self.player.effect_phase(self.transport, clock) {
            self.beat_phase.seek(position);
        }
        let timing = wavegraph_lfo::PhaseControl {
            increment: self.beat_phase.increment(),
            phase: Some(self.beat_phase.position()),
        };
        self.beat_phase.advance(N);
        if self.fx.filters.iter().any(|f| f.pick.enabled) {
            inserts
                .push(at(Message::FilterClock(
                    timing,
                    downbeat || self.gap_events,
                )))
                .map_err(|_| Error::Capacity)?;
        }
        for channel in Channel::ALL {
            let i = channel.index();
            let filter = self.fx.filters[i];
            if settings_changed
                && self
                    .previous_fx
                    .as_ref()
                    .map_or(FilterSettings::INITIAL, |fx| fx.filters[i])
                    != filter
            {
                inserts
                    .push(at(Message::BeatFilter(channel, filter)))
                    .map_err(|_| Error::Capacity)?;
            }
            let controls = self.fx.slicers[i];
            if controls.enabled || self.previous_fx.is_some_and(|fx| fx.slicers[i].enabled) {
                inserts
                    .push(at(Message::BeatSlicer(
                        channel,
                        controls,
                        self.slicer_steps[i],
                        timing,
                    )))
                    .map_err(|_| Error::Capacity)?;
            }
        }
        if let Some(channel) = self.fx.flanger_target {
            inserts
                .push(at(Message::BeatFlanger(
                    channel,
                    self.fx.beat_flanger,
                    timing,
                )))
                .map_err(|_| Error::Capacity)?;
        }
        self.player.panel_enabled = self.sequences;
        let mut available = [true; CHANNELS];
        let mut live_counts = [0; CHANNELS];
        let mut offsets = [None; CHANNELS];
        let mut changed_tracks = [false; CHANNELS];
        let recovering = core::mem::take(&mut self.gap_events);
        let routes = Routes(tracks);
        for (i, events) in self.events.iter_mut().enumerate() {
            let track = &tracks[i];
            let channel = Channel::ALL[i];
            let part = track.assignment.part;
            let previous = self.previous.as_ref().map(|tracks| &tracks[i]);
            let changed = previous.is_none() || changed_mask & (1 << i) != 0;
            changed_tracks[i] = changed;
            let old = previous.filter(|old| old.assignment == track.assignment);
            if old.is_none() {
                inserts
                    .push(at(Message::Insert(Channel::ALL[i], part)))
                    .map_err(|_| Error::Capacity)?;
            }
            if !recovering || old.is_none() {
                events.clear();
            }
            let arp = track.arp.enabled.then(|| ArpDestination {
                target: track.assignment,
                transpose: track.key_transpose(),
            });
            // Direct drum hits layer over the clip. A held synth gate takes over.
            available[i] = self.arps[i].select(
                arp,
                !part.is_kit() && track.voice.gate.note.is_some(),
                |assignment, e| arp::route(assignment.part, e, events, |e| wire(channel, e)),
            )? == NoteSource::Clip;
            let c = track.lfo;
            let was_enabled = old.is_some_and(|t| t.lfo.enabled);
            let amount = c.tick(
                &mut self.lfos[i],
                self.transport.bpm,
                !was_enabled || (c.sync && downbeat),
                N,
            );
            let mut offset = None;
            let mut bass_mod = None;
            if let Some(amount) =
                amount.or_else(|| (was_enabled && !c.enabled && part == Part::Bass).then_some(0.0))
            {
                let entity = (channel, track.assignment);
                match routes.get(entity).copied() {
                    Some(ModulationRoute::Bass(target)) if part == Part::Bass => {
                        bass_mod = Some(BassMessage::Modulate(target, amount));
                    }
                    Some(ModulationRoute::Offset { parameter, span }) => {
                        offset = ParameterOffset::new(entity, parameter, span, amount);
                    }
                    _ => (),
                }
            }
            let mut panel = if CACHE_CONTROLS && !changed && offset == self.offsets[i] {
                EventBatch::new()
            } else if CACHE_CONTROLS
                && !track.arp.enabled
                && offset.is_none()
                && old.is_none_or(|t| !t.arp.enabled && self.offsets[i].is_none())
            {
                track.events(old)?
            } else {
                track.adjusted_events(channel, old, offset, self.offsets[i])?
            };
            offsets[i] = offset;
            if part == Part::Sampler && (old.is_none() || self.previous_bpm != self.transport.bpm) {
                panel
                    .push(at(Message::Sampler(SampleMessage::Tempo(
                        self.transport.bpm,
                    ))))
                    .map_err(|_| Error::Capacity)?;
            }
            if changed
                && part == Part::Bass
                && self.transport.playing()
                && let Some(previous) = old
            {
                // Preset recall resets the turn counters. Compare against the
                // new preset so a simultaneous encoder turn still registers.
                let before = if previous.bass_preset == track.bass_preset {
                    &previous.bass
                } else {
                    &Controls::INITIAL
                };
                let clip = self.player.automation(channel);
                for knob in Knob::ALL {
                    if track.bass.turned_since(before, knob) {
                        // One second of audio, independent of BPM and DMA block size.
                        self.player.hold_knob(channel, knob, self.beat_rate);
                        let cc = knob.parameter().cc();
                        if clip.and_then(|a| a.get(cc)).is_some()
                            && let Some(value) = track.bass.restore(cc, track.voice)
                            && !panel.contains(&at(value))
                        {
                            // At a stop the retained value is unchanged, but
                            // the sounding value must still leave automation.
                            push_control(&mut panel, value);
                        }
                    }
                }
            }
            if available[i]
                && self.sequences[i]
                && old.is_some()
                && let Some(owned) = self.player.automation(Channel::ALL[i])
            {
                panel.retain(|event| match event.message {
                    Message::Bass(message) => owned.permits_panel(message),
                    _ => true,
                });
            }
            events
                .extend_from_slice(&panel)
                .map_err(|_| Error::Capacity)?;
            if part == Part::Sampler
                && (old.is_none() || self.recorder.status.take != self.previous_take)
            {
                events
                    .push(at(Message::Recording(self.recorder.status.take)))
                    .map_err(|_| Error::Capacity)?;
            }
            if let Some(message) = bass_mod {
                events.push(at(message)).map_err(|_| Error::Capacity)?;
            }
            if let Bank::Kit(hits, _) = &track.bank
                && !track.arp.enabled
            {
                let old_hits = old.as_ref().and_then(|t| match &t.bank {
                    Bank::Kit(hits, _) => Some(hits),
                    _ => None,
                });
                hits.panel
                    .append_since(old_hits.map_or(0, |h| h.panel.total()), events)?;
                hits.midi
                    .append_since(old_hits.map_or(0, |h| h.midi.total()), events)?;
            }
            live_counts[i] = events.len();
        }
        let mut mixer_events = if settings_changed {
            self.mixer.events(self.previous_mixer)
        } else {
            Vec::new()
        };
        let mut gates = self.echo_gates;
        let input_open = !self.fx.clocked_delay || self.fx.echo_input_open;
        let stepped = input_open
            && self.fx.clocked_delay
            && self.transport.playing()
            && self.beat_steps != [StepPattern::ALL; CHANNELS];
        let mut gate_step = |frame, step| {
            let mut tracks = if input_open { 0xf } else { 0 };
            if stepped {
                for (i, pattern) in self.beat_steps.iter().enumerate() {
                    if !pattern.active(step) {
                        tracks &= !(1 << i);
                    }
                }
            }
            if tracks != gates {
                let mut event = at(MixerMessage::SendGate { send: 1, tracks });
                event.frame = frame;
                mixer_events.push(event).map_err(|_| Error::Capacity)?;
                gates = tracks;
            }
            Ok(())
        };
        let step = if downbeat {
            0
        } else {
            self.player.position().map_or(0, |p| p.step)
        };
        gate_step(0, step)?;
        let recording = self.recording_request;
        let tape_mode = recording.options.tape;
        let cycle_steps = self.recorder.loop_beats(recording.options) << 2;
        let mut loop_edge = None;
        let player = &mut self.player;
        player.render_steps(
            N,
            self.transport,
            tracks,
            available,
            &mut |channel, event| {
                self.events[channel.index()]
                    .push(event)
                    .map_err(|_| Error::Capacity)
            },
            (&mut wire, &mut |frame, step| {
                if tape_mode && step.is_multiple_of(cycle_steps) {
                    loop_edge.get_or_insert(frame);
                }
                gate_step(frame, step)
            }),
        )?;
        self.previous_take = self.recorder.status.take;
        let tape = if tape_mode {
            self.recorder
                .prepare_tape(recording, tracks, self.mixer, self.transport, loop_edge)
        } else {
            None
        };
        if let Some(playback) = tape {
            mixer_events
                .insert(0, at(Message::Tape(playback)))
                .map_err(|_| Error::Capacity)?;
        }
        // Insert controls run at the DMA block rate. The clip adds to the
        // panel setting, so knob edits survive a loop, mute or transport stop.
        let shape_offsets =
            Channel::ALL.map(|c| player.automation(c).map_or(0, |a| a.shape_offset));
        for (i, track) in tracks.iter().enumerate() {
            let old = self.previous.as_ref().map(|tracks| &tracks[i]);
            if (changed_tracks[i]
                && old
                    .is_none_or(|t| t.assignment != track.assignment || t.inserts != track.inserts))
                || self.shape_offsets[i] != shape_offsets[i]
            {
                let mut slots = track.inserts;
                slots[0].add_shape(shape_offsets[i]);
                inserts
                    .push(at(Message::ChannelInserts(Channel::ALL[i], slots)))
                    .map_err(|_| Error::Capacity)?;
            }
        }
        for (i, (events, live)) in self.events.iter_mut().zip(live_counts).enumerate() {
            merge_live_events(events, live);
            let track = &tracks[i];
            // A held or latched chord owns this lane, so the only clip events
            // in this buffer are its frame-zero release and controller restore.
            self.arps[i].render(track.arp.config, self.transport.bpm, N, |assignment, e| {
                arp::route(assignment.part, e, events, |e| wire(Channel::ALL[i], e))
            })?;
        }
        let (reverb, delay, mut master, acid_levels) =
            if settings_changed || self.previous_bpm != self.transport.bpm {
                let returns = |device| {
                    self.fx.return_events(
                        self.previous_fx,
                        device,
                        self.transport.bpm,
                        self.previous_bpm,
                    )
                };
                let mut master = self.fx.master_events(self.previous_fx);
                let levels = core::array::from_fn(|i| {
                    if tracks[i].pump_panel() {
                        self.mixer.0[i].output_level()
                    } else {
                        0
                    }
                });
                if self.acid_levels != levels || self.previous_bpm != self.transport.bpm {
                    master
                        .push(at(Message::AcidSends(levels, self.transport.bpm)))
                        .map_err(|_| Error::Capacity)?;
                }
                (
                    returns(Device::Reverb),
                    returns(Device::Delay),
                    master,
                    levels,
                )
            } else {
                (Vec::new(), Vec::new(), Vec::new(), self.acid_levels)
            };
        let mut hoover_levels = self.hoover_levels;
        if settings_changed {
            hoover_levels = Channel::ALL.map(|channel| {
                let i = channel.index();
                if tracks[i].assignment.part == Part::Hoover
                    && !tracks[i].inserts.iter().any(|insert| insert.enabled())
                    && !self.fx.slicers[i].enabled
                    && !self.fx.filters[i].pick.enabled
                    && self.fx.flanger_target != Some(channel)
                {
                    self.mixer.0[i].output_level()
                } else {
                    0
                }
            });
            if hoover_levels != self.hoover_levels {
                let event = at(Message::HooverLevels(hoover_levels));
                inserts.push(event).map_err(|_| Error::Capacity)?;
                master.push(event).map_err(|_| Error::Capacity)?;
            }
        }
        if self.cue.len != 0 {
            master
                .push(at(Message::Cue(self.cue)))
                .map_err(|_| Error::Capacity)?;
        }
        let mut drums = [[DrumLamp::Off; 6]; CHANNELS];
        let mut wave_frames = [0; CHANNELS];
        let mut bass_cycles = [None; CHANNELS];
        let mut reduction = 0;
        self.patch.render(
            &mut self.kernels,
            buses,
            &[
                &self.events[0],
                &self.events[1],
                &self.events[2],
                &self.events[3],
                &mixer_events,
                &reverb,
                &delay,
                &inserts,
                &master,
            ],
            |object, event| match event.message {
                Message::GainReduction(value) => {
                    reduction = value;
                    Ok(())
                }
                Message::WaveFrame(index) => {
                    wave_frames[usize::from(object)] = index;
                    Ok(())
                }
                Message::BassCycle => {
                    bass_cycles[usize::from(object)] = Some(event.frame);
                    Ok(())
                }
                Message::DrumLamps(lamps) => {
                    drums[usize::from(object)] = lamps;
                    Ok(())
                }
                _ => Err(event),
            },
        )?;
        if tape_mode {
            let input = tape_input(
                buses,
                self.mixer,
                self.recorder.status.source,
                self.recorder.status.mix,
            );
            self.recorder
                .print_tape(recording, self.transport, loop_edge, tape, input);
        } else {
            self.recorder
                .process(recording, tracks, self.transport, player.downbeat, buses);
        }
        self.shape_offsets = shape_offsets;
        self.position = player.position();
        self.drums = drums;
        self.wave_frames = wave_frames;
        self.bass_cycles = bass_cycles;
        self.reduction = reduction;
        self.offsets = offsets;
        if let Some(previous) = self.previous.as_mut() {
            if settings_changed {
                for (i, changed) in changed_tracks.into_iter().enumerate() {
                    if changed {
                        previous[i] = tracks[i];
                    }
                }
            }
        } else {
            self.previous = Some(*tracks);
        }
        self.acid_levels = acid_levels;
        self.hoover_levels = hoover_levels;
        if settings_changed {
            self.previous_mixer = Some(self.mixer);
            self.previous_fx = Some(self.fx);
        }
        self.echo_gates = gates;
        self.previous_bpm = self.transport.bpm;
        self.cue = Cue::EMPTY;
        Ok(master_channels(buses, self.half_gain)[0])
    }
}

/// Merge panel changes at frame zero with the already time-ordered clip stream.
fn merge_live_events(events: &mut [Event<Message>], live: usize) {
    // On a takeover, release the old gate and apply controls before a live strike.
    // Only sort the live prefix. Same-tick MIDI events retain their file order.
    for i in 1..live {
        let mut j = i;
        while let Some(prev) = j.checked_sub(1) {
            if event_order(&events[j]) >= event_order(&events[prev]) {
                break;
            }
            events.swap(j, prev);
            j = prev;
        }
    }
    let mut left = 0;
    let mut right = live;
    while left < right && right < events.len() && events[right].frame == 0 {
        if event_order(&events[right]) < event_order(&events[left]) {
            events[left..=right].rotate_right(1);
            right = right.saturating_add(1);
        }
        left = left.saturating_add(1);
    }
}

fn event_order(event: &Event<Message>) -> u8 {
    match event.message {
        Message::Assign(_) => 0,
        Message::Mono(MonoMessage::NoteOff(_))
        | Message::Wavetable(WaveMessage::NoteOff(_))
        | Message::Fm(FmMessage::NoteOff(_))
        | Message::Hoover(HooverMessage::NoteOff(_))
        | Message::Guitar(GuitarMessage::NoteOff(_))
        | Message::Supersaw(SawMessage::NoteOff(_))
        | Message::Sampler(SampleMessage::NoteOff(_) | SampleMessage::Stop)
        | Message::Bass(BassMessage::NoteOff(_) | BassMessage::Reset)
        | Message::Drum(DrumMessage::Stop) => 1,
        Message::Mono(MonoMessage::NoteOn { .. })
        | Message::Wavetable(WaveMessage::NoteOn { .. })
        | Message::Fm(FmMessage::NoteOn { .. })
        | Message::Hoover(HooverMessage::NoteOn { .. })
        | Message::Guitar(GuitarMessage::NoteOn { .. } | GuitarMessage::Slide { .. })
        | Message::Supersaw(SawMessage::NoteOn { .. })
        | Message::Sampler(SampleMessage::NoteOn(_))
        | Message::Bass(BassMessage::NoteOn { .. })
        | Message::Drum(DrumMessage::Trigger(_, _)) => 3,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    mod arpeggiator;
    mod chord_memory;
    mod control_cache;
    mod guitar;
    mod hoover;
    mod modulation;
    mod presets;
    mod sampler;
    mod trs;
    use super::*;
    use crate::{
        keys::{KeyMap, Keys, MidiAction, Piano, decode_midi},
        panel::Channel,
    };
    use wavegraph_fx::{Delay, Reverb, SidechainDucker};

    const DRY_BUS: usize = 14;
    const REVERB_SEND: usize = 15;
    const DELAY_SEND: usize = 16;
    const BASS_INSERT: usize = STRIP_BUS + Channel::Three.index();
    const FX_WITHOUT_DYNAMICS: Fx = Fx {
        dynamics_enabled: false,
        ..Fx::INITIAL
    };

    fn capture_master<const N: usize>(
        buses: &[[I24; N]; BUS_COUNT],
        half_gain: bool,
        mut write: impl FnMut(&[[i32; 2]]) -> usize,
    ) {
        let mut staging = [[0; 2]; N];
        let tail = stage_capture(buses, half_gain, &mut staging, &mut write);
        if !tail.is_empty() {
            write(tail);
        }
    }

    fn select_instrument(nav: &mut Navigation, target: Part) {
        use crate::panel::PageButton;
        nav.press(PageButton::HoldEdit);
        nav.turn(
            0,
            target
                .picker_index()
                .saturating_sub(nav.part().picker_index()),
        );
        nav.press(PageButton::Edit);
    }

    #[test]
    fn assigning_the_organ_plays_a_minor_seventh_two_octaves_below_one_key() {
        let channel = Channel::Two;
        let mut keys = Keyboard::<1>::new();
        keys.nav.focus = channel;
        keys.tracks[channel.index()].reassign(channel, Assignment::new(Part::Wavetable));
        keys.press(note(62, 100));
        let track = &mut keys.tracks[channel.index()];
        let tuning = Tuning::new(44_100, 1).expect("clock");
        let mut organ =
            Wavetable::from_delta_banks(&tuning, &crate::assets::WAVETABLES).expect("banks");
        let events = track.wave_events(None);
        let mut out = [I24::default(); 128];
        dispatch(
            &mut organ,
            &mut ProcessContext {
                frames: out.len(),
                inputs: &[],
                outputs: &mut [&mut out],
                events: &events,
                emit: &mut Err,
            },
            |m| match m {
                Message::Wavetable(m) => Some(m),
                _ => None,
            },
        );
        assert!(events.contains(&at(WaveMessage::NoteOn {
            note: 38,
            velocity: 100
        })));
        assert!(events.contains(&at(WaveMessage::VoiceMode(VoiceMode::Chord(
            Chord::MINOR_SEVENTH
        )))));
        assert!(out.iter().any(|s| s.inner() != 0));
        assert!(track.uses_house_patterns());
        track.polyphony.edit(-1, 0, false, 0);
        assert!(!track.uses_house_patterns());
        track.polyphony.edit(1, 0, false, 0);
        assert_eq!(crate::panel::Polyphony::label(track.polyphony.mode), "m7");
        track.reassign(channel, Assignment::new(Part::Fm));
        assert_eq!(track.polyphony.mode, VoiceMode::Poly);
        assert_eq!(track.voice.transpose, 0);
    }

    #[test]
    fn both_organ_programs_limit_hard_strikes_before_the_mixer() -> Result<(), Error> {
        with_instrument(44_100, |instrument| {
            let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
            let mut keys = Keys::<1>::new();
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            for (channel, (bank, velocity)) in
                Channel::ALL
                    .into_iter()
                    .zip([(0, 32), (0, 127), (1, 32), (1, 127)])
            {
                let track = &mut tracks[channel.index()];
                track.reassign(channel, Assignment::new(Part::Wavetable));
                track.turn_algorithm(View::Scope, None, bank);
                keys.midi(channel, MidiAction::On(note(62, velocity)), track);
                keys.snapshot(channel, track);
            }

            // Velocity 127 should give twice the amplitude of 32 on both
            // the House and Analog banks in upper flash.
            // Converting the two signals to Q23 can differ by one count.
            instrument.render(tracks, &mut buses)?;
            for [soft, hard] in [
                [Channel::One, Channel::Two],
                [Channel::Three, Channel::Four],
            ] {
                let quiet = &buses[soft.source_bus()];
                assert!(quiet.iter().any(|s| s.inner() != 0));
                for (a, b) in quiet.iter().zip(&buses[hard.source_bus()]) {
                    assert!(b.inner().abs_diff(2 * a.inner()) <= 1);
                }
            }
            Ok(())
        })
    }

    #[test]
    fn edit_page_cycles_each_polysynth_and_recalls_its_chord() {
        use crate::panel::PageButton;
        for part in [Part::Wavetable, Part::Supersaw, Part::Fm, Part::Hoover] {
            let mut nav = Navigation::INITIAL;
            nav.rack.assignments[0] = Assignment::new(part);
            let mut track = Track::new(nav.rack.assignments[0]);
            if part == Part::Wavetable {
                track.turn_algorithm(View::Scope, None, 2); // Start in Poly on Resonant Saw.
            }
            nav.press(PageButton::Edit);
            assert_eq!(nav.view, View::VoiceMode);
            let old = track;
            track.polyphony.edit(1, 2, false, 0);
            let mode = VoiceMode::Chord(Chord::MAJOR.turn(2));
            let msg = match part {
                Part::Fm => at(FmMessage::VoiceMode(mode)),
                Part::Hoover => at(HooverMessage::VoiceMode(mode)),
                Part::Supersaw => at(SawMessage::VoiceMode(mode)),
                _ => at(WaveMessage::VoiceMode(mode)),
            };
            assert_eq!(
                track.events(Some(&old)).expect("mode edit").as_slice(),
                &[msg]
            );
            track.polyphony.edit(0, 0, true, 0);
            assert_eq!(track.polyphony.mode, VoiceMode::Unison);
            track.polyphony.edit(0, 0, true, 0);
            assert_eq!(track.polyphony.mode, VoiceMode::Poly);
            track.polyphony.edit(0, 0, true, 0);
            assert_eq!(track.polyphony.mode, mode);
            assert_eq!(crate::panel::Polyphony::label(mode), "Maj7");
            track.polyphony.edit(-2, 9, false, 0);
            assert_eq!(track.polyphony.mode, VoiceMode::Spread(59));
            track.polyphony.edit(-1, 0, false, 1);
            assert_eq!(crate::panel::Polyphony::label(track.polyphony.mode), "m7");
            track.polyphony.edit(0, -1, false, 0);
            assert_eq!(track.polyphony.mode, mode);
            nav.press(PageButton::Edit);
            assert_eq!(nav.view, View::Scope);
            nav.press(PageButton::Edit);
            nav.turn(0, 1);
            assert_eq!((nav.part(), nav.view), (Part::Bass, View::Scope));
        }
    }

    #[test]
    fn lfo_page_and_mod_wheel_follow_the_assigned_bass_channel() -> Result<(), Error> {
        use crate::panel::PageButton;
        use wavegraph_303::Destination;
        let mut nav = Navigation::INITIAL;
        nav.press(PageButton::Lfo);
        assert_eq!(nav.view, View::Lfo);
        nav.turn(0, 1);
        assert_eq!((nav.view, nav.focus), (View::Lfo, Channel::Two));
        nav.press(PageButton::Lfo);
        assert_eq!(nav.view, View::Scope);
        nav.press(PageButton::Lfo);
        nav.turn(0, 1);
        nav.press(PageButton::Lfo);
        assert_eq!((nav.view, nav.focus), (View::Scope, Channel::Three));

        with_instrument(8192, |rack| {
            let mut tracks = Track::rack(nav.rack.assignments);
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let mut keys = Keys::<1>::new();
            // Square -> cutoff on bass 2; the wheel must also work off-page.
            tracks[1].lfo.edit(Part::Bass, 0, [3, 0, 0, 1], true);
            for (status, value) in [(0xb1, 127), (0xb2, 0)] {
                let (ch, cc) = decode_midi([11, status, 1, value]).expect("CC1");
                keys.midi(ch, cc, &mut tracks[ch.index()]);
            }
            assert_eq!(tracks[0].lfo, crate::lfo::Controls::INITIAL);
            assert_eq!(tracks[2].lfo.depth, 0);
            assert!(!tracks[2].lfo.enabled);
            rack.render(tracks, &mut buses)?;
            assert!(rack.events[1].contains(&at(BassMessage::Modulate(Destination::Cutoff, 1.0))));
            tracks[1].lfo.edit(Part::Bass, 0, [0; 4], true);
            rack.render(tracks, &mut buses)?;
            assert!(rack.events[1].contains(&at(BassMessage::Modulate(Destination::Cutoff, 0.0))));
            Ok(())
        })
    }

    #[test]
    fn synced_lfo_counts_missed_frames_and_restarts_on_play() -> Result<(), Error> {
        with_instrument(8192, |rack| {
            let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
            tracks[0].lfo.edit(Part::Bass, 1, [2, 0, 127, 0], true);
            rack.transport.bpm = 120;
            rack.sequences = [false; CHANNELS];
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let pitch = |amount| {
                at(BassMessage::Modulate(
                    wavegraph_303::Destination::Pitch,
                    amount,
                ))
            };
            rack.render(tracks, &mut buses)?;
            assert!(rack.events[0].contains(&pitch(-1.0)));
            rack.skip_frames(896, |_, _, _| {})?;
            rack.render(tracks, &mut buses)?;
            assert!(rack.events[0].contains(&pitch(-0.5)));
            rack.transport.toggle();
            rack.render(tracks, &mut buses)?;
            assert!(rack.events[0].contains(&pitch(-1.0)));
            Ok(())
        })
    }

    fn note(number: u8, velocity: u8) -> Note {
        Note { number, velocity }
    }

    fn check_factory_slide_recovery(
        blocks: usize,
        change: impl Fn(&mut Instrument<'_>),
        expected: u8,
    ) -> Result<(), Error> {
        use crate::{
            bass::CC_SLIDE,
            midi_out::{Batch, OutputQueue},
        };
        use fm1_audio::OUTPUT_FRAMES;

        for gap in [false, true] {
            with_instrument(44_118, |engine| {
                let tracks = Track::rack(Navigation::INITIAL.rack.assignments);
                let mut buses = [[I24::default(); OUTPUT_FRAMES]; BUS_COUNT];
                let mut out = OutputQueue::default();
                out.connect(true);
                let session = out.session().expect("connected");
                let mut batch = Batch::default();
                let mut slide = None;
                let mut render = |engine: &mut Instrument<'_>,
                                  out: &mut OutputQueue,
                                  batch: &mut Batch| {
                    batch.begin(session);
                    engine.render_with_midi(&tracks, true, &mut buses, |c, e| batch.push(c, e))?;
                    out.append(batch);
                    let mut packets = [[0; 4]; 16];
                    loop {
                        let (revision, count) = out.peek(&mut packets);
                        if count == 0 {
                            break;
                        }
                        for &[_, status, cc, value] in &packets[..count] {
                            if (status, cc) == (0xb0, CC_SLIDE) {
                                slide = Some(value);
                            }
                        }
                        out.sent(revision, count);
                    }
                    Ok::<_, Error>(slide)
                };
                engine.transport.toggle();
                let mut receiver = None;
                for _ in 0..1000 {
                    receiver = render(engine, &mut out, &mut batch)?;
                    if receiver == Some(127) {
                        break;
                    }
                }
                assert_eq!(receiver, Some(127), "first factory slide on channel 1");

                if gap {
                    out.silence();
                    let frames = blocks.checked_mul(OUTPUT_FRAMES).expect("test frame count");
                    engine.skip_frames(frames, |c, cc, value| {
                        batch.remember_cc(c, cc, value);
                    })?;
                } else {
                    for _ in 0..blocks {
                        render(engine, &mut out, &mut batch)?;
                    }
                }
                change(engine);
                assert_eq!(
                    render(engine, &mut out, &mut batch)?,
                    Some(expected),
                    "blocks = {blocks}, gap = {gap}"
                );
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn skipped_factory_slide_off_reaches_the_midi_receiver() -> Result<(), Error> {
        // The slide is still on after one block and releases within six.
        check_factory_slide_recovery(1, |_| {}, 127)?;
        check_factory_slide_recovery(6, |_| {}, 0)
    }

    #[test]
    fn stopping_during_a_gap_leaves_slide_off() -> Result<(), Error> {
        check_factory_slide_recovery(6, |engine| engine.transport.toggle(), 0)
    }

    #[test]
    fn muting_during_a_gap_leaves_slide_off() -> Result<(), Error> {
        check_factory_slide_recovery(
            6,
            |engine| engine.sequences[Channel::One.index()] = false,
            0,
        )
    }

    #[test]
    fn dropped_time_keeps_the_next_factory_kick_and_note_on_the_dac_timeline() -> Result<(), Error>
    {
        extern crate alloc;
        use alloc::vec::Vec as TestVec;
        type Playback = (TestVec<(usize, Channel, u8)>, TestVec<Option<Position>>);
        fn run(gap: bool) -> Result<Playback, Error> {
            let mut attacks = TestVec::new();
            let mut positions = TestVec::new();
            with_instrument(44_118, |engine| {
                let tracks = Track::rack(Navigation::INITIAL.rack.assignments);
                let mut buses = [[I24::default(); 128]; BUS_COUNT];
                engine.transport.toggle();
                engine.render(tracks, &mut buses)?;
                // This span contains a gate release and a kick. Discard their
                // output and compare the following bar to uninterrupted playback.
                const BLOCKS: usize = 350;
                if gap {
                    engine.skip_frames(BLOCKS * 128, |_, _, _| {})?;
                    assert!(
                        engine
                            .events
                            .iter()
                            .flatten()
                            .any(|e| matches!(e.message, Message::Bass(BassMessage::NoteOff(_))))
                    );
                } else {
                    let (mut off, mut kick) = (false, false);
                    for _ in 0..BLOCKS {
                        engine.render_with_midi(&tracks, true, &mut buses, |c, e| {
                            match e.message {
                                MidiMessage::Off(_) => off = true,
                                MidiMessage::On(n) if c == Channel::Three && n.number == 36 => {
                                    kick = true
                                }
                                _ => (),
                            }
                        })?;
                    }
                    assert!(off && kick);
                }
                for block in 0..400 {
                    engine.render_with_midi(&tracks, true, &mut buses, |c, e| {
                        if let MidiMessage::On(n) = e.message {
                            attacks.push((block * 128 + e.frame, c, n.number));
                        }
                    })?;
                    positions.push(engine.position);
                }
                Ok(())
            })?;
            Ok((attacks, positions))
        }
        let continuous = run(false)?;
        assert!(
            continuous
                .0
                .iter()
                .any(|&(_, c, n)| c == Channel::Four && n == 36)
        );
        assert_eq!(run(true)?, continuous);
        Ok(())
    }

    #[test]
    fn merging_live_controls_preserves_same_tick_midi_order() {
        let cutoff = at(BassMessage::CutoffHz(800.0));
        let off = at(BassMessage::NoteOff(38));
        let on = at(BassMessage::NoteOn {
            note: 41,
            accent: true,
            slide: false,
        });
        let resonance = at(BassMessage::Resonance(0.75));
        let mut events = [cutoff, off, on, resonance];
        merge_live_events(&mut events, 1);
        assert_eq!(events, [off, cutoff, on, resonance]);
    }

    struct Keyboard<const N: usize> {
        piano: Piano<N>,
        keys: Keys<N>,
        nav: Navigation,
        tracks: [Track; CHANNELS],
    }

    impl<const N: usize> Keyboard<N> {
        fn new() -> Self {
            Self {
                piano: Piano::new(),
                keys: Keys::new(),
                nav: Navigation::SYNTH_RACK,
                tracks: Track::TEST_TRACKS,
            }
        }

        fn shift_octave(&mut self, delta: i8) {
            self.piano.shift_octave(delta);
        }

        fn press(&mut self, note: Note) {
            let before = self.piano.held.clone();
            let channel = self.nav.focus;
            let i = channel.index();
            self.piano.keyboard_note(
                channel,
                self.nav.rack.assignments[i],
                note,
                KeyMap::for_track(&self.tracks[i]),
                false,
            );
            self.keys.panel(&before, &self.piano.held, &self.tracks);
            self.snapshot();
        }

        fn release(&mut self, note: u8) {
            let before = self.piano.held.clone();
            self.piano.release(note);
            self.keys.panel(&before, &self.piano.held, &self.tracks);
            self.snapshot();
        }

        fn snapshot(&mut self) {
            for channel in Channel::ALL {
                self.keys
                    .snapshot(channel, &mut self.tracks[channel.index()]);
            }
        }

        fn gates(&self) -> [Gate; 3] {
            core::array::from_fn(|i| self.tracks[i].voice.gate)
        }

        fn poly_keys(&self) -> [PolyKey; POLYPHONY] {
            self.tracks[1].poly_keys
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "The audio sample rates in these tests fit in an f32 exactly"
    )]
    fn with_instrument(
        rate_hz: u32,
        test: impl FnOnce(&mut Instrument<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let rate = (rate_hz, 1);
        let programs = Programs::decode()?;
        let kernels = crate::simd::Kernels::detect();
        let tuning = Tuning::new(rate.0, rate.1).expect("audio sample clock");
        let drums = DrumKits::new(rate);
        // Some transport tests run below audio rates with the strings idle.
        let mut leads = [const { GuitarPlayer::Empty }; CHANNELS];
        let [one, two, three, four] = &mut leads
            .each_mut()
            .map(|lead| Node::new(&tuning, &drums, rate_hz as f32, kernels, lead));
        let mut mixer = FxMixer(
            ChannelMixer::new()
                .with_boost()
                .with_dry_headroom(DRY_HEADROOM),
        );
        let mut echo_storage = vec![0; crate::bass::space::echo_samples(rate_hz)];
        let mut plate_storage = vec![0.0; wavegraph_303::reverb::Reverb::FRAMES];
        let mut master = Master::new(rate_hz, &mut echo_storage, &mut plate_storage, kernels);
        let mut storage = [0_i32; wavegraph_fx::REVERB_SAMPLES];
        let mut reverb = FxNode(Reverb::new(&mut storage));
        let mut line = [0; 44_118];
        let mut delay = FxNode(Delay::new(&mut line, rate_hz).expect("delay sample clock"));
        let mut inserts = crate::inserts::ChannelInserts::new(rate_hz, kernels);
        let mut nodes: [&mut AudioProcess<'_>; 9] = [
            one,
            two,
            three,
            four,
            &mut mixer,
            &mut reverb,
            &mut delay,
            &mut inserts,
            &mut master,
        ];
        let mut events = [const { RoutedEvents::new() }; CHANNELS];
        test(&mut programs.bind(&mut nodes, &mut events, rate, kernels)?)
    }

    #[test]
    fn keys_keep_their_owner_with_three_parts_and_polyphonic_organ() {
        let mut keys = Keyboard::<5>::new();
        let (a, c, e, g, bass) = (
            note(69, 35),
            note(72, 113),
            note(76, 64),
            note(79, 100),
            note(55, 96),
        );
        keys.press(a);
        keys.press(c);
        let [mono, _, _] = keys.gates();
        assert_eq!(mono.note, Some(c));
        keys.nav.focus = Channel::Two;
        keys.press(e);
        keys.press(g);
        assert_eq!(keys.poly_keys()[0].note, Some(g));
        assert_eq!(keys.poly_keys()[1].note, Some(e));
        keys.nav.focus = Channel::Three;
        keys.press(bass);
        keys.release(c.number);
        assert_eq!(
            keys.gates().map(|g| g.note),
            [Some(a), Some(g), Some(note(43, 96))]
        );
        keys.release(g.number);
        assert_eq!(keys.poly_keys()[0].note, Some(e));
        assert_eq!(keys.gates()[1].note, Some(e));
        keys.release(e.number);
        keys.release(bass.number);
        keys.release(a.number);
        assert_eq!(keys.gates().map(|g| g.note), [None, None, None]);
        keys.nav.focus = Channel::One;
        keys.press(a);
        assert_ne!(keys.gates()[0].phrase, mono.phrase);
        keys.release(a.number);
    }

    #[test]
    fn octave_follows_the_keyboard_and_held_keys_keep_their_pitch_and_part() {
        let mut keys = Keyboard::<4>::new();
        keys.shift_octave(1);
        keys.press(note(53, 80)); // F3 plays F4 on the monosynth.
        keys.nav.turn(0, 1);
        keys.press(note(57, 90)); // A4 before the organ's transpose.
        keys.shift_octave(-1);
        keys.press(note(65, 95)); // F4 before the organ's transpose.
        keys.nav.turn(0, 1);
        keys.shift_octave(-1);
        keys.press(note(77, 105)); // F5 plays F3 on the 303 with OCT−.
        assert_eq!(
            keys.gates().map(|gate| gate.note),
            [Some(note(65, 80)), Some(note(65, 95)), Some(note(53, 105))]
        );
        keys.release(65);
        assert_eq!(keys.poly_keys()[0].note, Some(note(69, 90)));
        keys.release(53);
        assert_eq!(
            keys.gates().map(|gate| gate.note),
            [None, Some(note(69, 90)), Some(note(53, 105))]
        );
        keys.release(77);
        keys.release(57);
        assert_eq!(keys.gates().map(|gate| gate.note), [None; 3]);
    }

    #[test]
    fn octave_limits_compose_with_select_transpose() {
        for (step, key, transpose, pitch, name) in
            [(-1, 54, -12, 6, *b"F#-1"), (1, 79, 12, 127, *b"G9  ")]
        {
            let mut keys = Keyboard::<1>::new();
            for _ in 0..5 {
                keys.shift_octave(step);
            }
            keys.press(note(key, 100));
            let mut parts = Track::TEST_TRACKS;
            parts[0].turn_select(transpose);
            let voice = &mut parts[0].voice;
            voice.gate = keys.gates()[Channel::One.index()];
            assert_eq!(voice.sounding(), Some(note(pitch, 100)));
            assert_eq!(voice.note_name(), name);
        }
    }

    #[test]
    fn either_organ_key_can_sustain_a_shared_pitch() {
        for (first, last) in [(65, 53), (53, 65)] {
            let mut keys = Keyboard::<2>::new();
            keys.nav.turn(0, 1);
            keys.press(note(65, 60));
            keys.shift_octave(1);
            keys.press(note(53, 100));
            let mut parts = Track::TEST_TRACKS;
            parts[1].poly_keys = keys.poly_keys();
            let strike = |velocity| at(WaveMessage::NoteOn { note: 41, velocity });
            assert_eq!(
                parts[1]
                    .wave_events(Some(&Track::TEST_TRACKS[1]))
                    .as_slice(),
                &[strike(60), strike(100)]
            );
            let both = parts;
            keys.release(first);
            parts[1].poly_keys = keys.poly_keys();
            assert!(parts[1].wave_events(Some(&both[1])).is_empty());
            let remaining = parts;
            keys.release(last);
            parts[1].poly_keys = keys.poly_keys();
            assert_eq!(
                parts[1].wave_events(Some(&remaining[1])).as_slice(),
                &[at(WaveMessage::NoteOff(41))]
            );
        }
    }

    #[test]
    fn knob_one_preserves_both_cutoffs_and_sends_the_initial_monosynth_cutoff() {
        let mut parts = Track::TEST_TRACKS;
        let initial = parts;
        assert_eq!(initial[0].voice.cutoff_hz(), 5000);
        assert_eq!(
            initial[0].monophonic_events(None).as_slice(),
            &[
                at(MonoMessage::Waveform(Waveform::Sine)),
                at(MonoMessage::CutoffHz(5000)),
                at(MonoMessage::VcaEnvelope(parts[0].voice_envelope.adsr())),
            ]
        );
        parts[0].turn_knobs([-6, 0, 0, 0]);
        assert_eq!(parts[2].bass, Controls::INITIAL);
        parts[2].turn_knobs([3, 0, 0, 0]);
        assert_eq!(parts[2].bass.readout(Knob::Cutoff).1, 1000);
        parts[0].voice_envelope.turn([1, -1, 2, -2]);
        let mono = &mut parts[0].voice;
        assert_eq!(mono.cutoff_hz(), 2500);
        mono.turn_waveform(Part::Mono, 2);
        mono.gate.note = Some(note(69, 80));
        assert_eq!(
            parts[0].monophonic_events(Some(&initial[0])).as_slice(),
            &[
                at(MonoMessage::Waveform(Waveform::Sawtooth)),
                at(MonoMessage::CutoffHz(2500)),
                at(MonoMessage::VcaEnvelope(parts[0].voice_envelope.adsr())),
                at(MonoMessage::NoteOn {
                    note: 69,
                    velocity: 80
                }),
            ]
        );
        let held = parts;
        parts[0].voice.turn_cutoff(i8::MIN);
        assert_eq!(
            parts[0].monophonic_events(Some(&held[0])).as_slice(),
            &[at(MonoMessage::CutoffHz(10))]
        );
        parts[0].voice.turn_cutoff(i8::MAX);
        assert_eq!(parts[0].voice.cutoff_hz(), 20000);
        let open = parts;
        parts[0].voice.turn_cutoff(1);
        assert!(parts[0].monophonic_events(Some(&open[0])).is_empty());
        assert_eq!(parts[2].bass.readout(Knob::Cutoff).1, 1000);
    }

    #[test]
    fn mono_retriggers_after_a_short_gap_and_plays_overlapping_keys_legato() {
        let mut keys = Keyboard::<2>::new();
        let mut parts = Track::TEST_TRACKS;
        keys.press(note(60, 80));
        parts[0].voice.gate = keys.gates()[0];
        let first = parts;
        let play = |number| {
            at(MonoMessage::NoteOn {
                note: number,
                velocity: 80,
            })
        };

        // Both edges fit between DMA blocks, even at the same pitch and velocity.
        keys.release(60);
        keys.press(note(60, 80));
        parts[0].voice.gate = keys.gates()[0];
        assert_eq!(
            parts[0].monophonic_events(Some(&first[0])).as_slice(),
            &[at(MonoMessage::NoteOff(60)), play(60)]
        );

        let repeated = parts;
        keys.press(note(67, 80));
        parts[0].voice.gate = keys.gates()[0];
        assert_eq!(
            parts[0].monophonic_events(Some(&repeated[0])).as_slice(),
            &[play(67)]
        );
        let legato = parts;
        keys.release(67);
        parts[0].voice.gate = keys.gates()[0];
        assert_eq!(
            parts[0].monophonic_events(Some(&legato[0])).as_slice(),
            &[play(60)]
        );
    }

    #[test]
    fn filter_page_routes_edits_to_the_selected_envelope() -> Result<(), Error> {
        for part in [Part::Mono, Part::Polysynth] {
            let mut track = Track::factory(Channel::One, Assignment::new(part));
            let initial = track;
            track.turn_knobs([0, 1, 2, 0]);
            assert_eq!(
                track.events(Some(&initial))?.as_slice(),
                &[
                    at(MonoMessage::FilterEnvelopeDepth(
                        initial.synth_controls().depth + 1
                    )),
                    at(MonoMessage::OscillatorShape(2)),
                ]
            );
            track.edit_panel(View::Envelope, 1, [0; 4], false);
            track.turn_algorithm(View::Envelope, None, -1);
            track.edit_panel(View::Envelope, 0, [1, 0, -5, 0], false);
            let independent = track;
            assert_ne!(
                independent.synth_controls().envelope,
                initial.synth_controls().envelope
            );
            assert_eq!(independent.voice_envelope, initial.voice_envelope);
            assert_eq!(
                independent.synth_controls().source,
                FilterEnvelopeSource::Filter
            );
            track.turn_algorithm(View::Envelope, None, 1);
            track.edit_panel(View::Envelope, 0, [1, 0, -5, 0], false);
            assert_eq!(
                track.synth_controls().envelope,
                independent.synth_controls().envelope
            );
            assert_eq!(
                track.events(Some(&independent))?.as_slice(),
                &[
                    at(MonoMessage::VcaEnvelope(track.voice_envelope.adsr())),
                    at(MonoMessage::FilterEnvelopeSource(FilterEnvelopeSource::Amp)),
                ]
            );
        }
        Ok(())
    }

    #[test]
    fn polysynth_sustains_a_second_midi_note_when_the_first_is_released() -> Result<(), Error> {
        with_instrument(8_000, |rack| {
            let mut tracks = Track::TEST_TRACKS;
            let mut keys = Keys::<2>::new();
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let channel = Channel::One;
            tracks[0] = Track::factory(channel, Assignment::new(Part::Polysynth));
            tracks[0].voice_envelope = EnvelopeControls::new(wavegraph_monosynth::Adsr::GATE);
            for n in [60, 67] {
                keys.midi(channel, MidiAction::On(note(n, 96)), &mut tracks[0]);
            }
            keys.snapshot(channel, &mut tracks[0]);
            rack.render(tracks, &mut buses)?;
            for n in [60, 67] {
                assert!(rack.events[0].contains(&at(MonoMessage::NoteOn {
                    note: n,
                    velocity: 96
                })));
            }
            for n in [60, 67] {
                keys.midi(channel, MidiAction::Off(n), &mut tracks[0]);
                keys.snapshot(channel, &mut tracks[0]);
                rack.render(tracks, &mut buses)?;
                assert_eq!(rack.events[0].as_slice(), &[at(MonoMessage::NoteOff(n))]);
                assert_eq!(
                    buses[channel.source_bus()].iter().any(|s| s.inner() != 0),
                    n == 60
                );
            }
            Ok(())
        })
    }

    #[test]
    fn plays_at_strike_velocity_and_releases_the_transposed_note() -> Result<(), Error> {
        // At this rate the 5 kHz default is above Nyquist, so the square keeps its exact levels.
        with_instrument(8_000, |instrument| {
            let mut buses = [[I24::default(); 32]; BUS_COUNT];
            let mut parts = Track::TEST_TRACKS;
            parts[0]
                .voice_envelope
                .turn([i8::MIN, i8::MIN, i8::MAX, i8::MIN]);
            assert_eq!(parts[0].voice.note_name(), *b"--  ");
            assert_eq!(
                instrument.render(parts, &mut buses)?.map(I24::inner),
                [0; 32]
            );
            parts[0].voice.turn_waveform(Part::Mono, -1);
            assert_eq!(parts[0].voice.mono_waveform().1, b"SQUARE  ");
            for velocity in [32, 96, 32] {
                let mono = &mut parts[0].voice;
                mono.gate.note = Some(note(69, velocity));
                mono.transpose = 12;
                assert_eq!(mono.note_name(), *b"A5  ");
                instrument.render(parts, &mut buses)?;
                let level = (32767 * i32::from(velocity)) >> 3;
                let voice = &buses[Channel::One.source_bus()];
                assert!(
                    voice[12..]
                        .iter()
                        .all(|sample| sample.inner().abs() == level)
                );
            }
            parts[0].voice.gate.note = None;
            parts[0].voice.transpose = 0;
            let release = instrument.render(parts, &mut buses)?.map(I24::inner);
            assert!(release[0].abs() > release[14].abs());
            assert_ne!(release[14], 0);
            assert_eq!(release[15..], [0; 17]);
            Ok(())
        })
    }

    #[test]
    fn kit_scope_and_lamps_follow_live_pads_with_transport_stopped_and_fader_down()
    -> Result<(), Error> {
        use DrumLamp::{Off, Strike, Tail};
        with_instrument(44_100, |instrument| {
            let mut parts = Track::TEST_TRACKS;
            let channel = Channel::Two;
            let i = channel.index();
            let assignment = Assignment {
                part: Part::Tr909,
                generation: 1,
            };
            parts[i] = Track::factory(channel, assignment); // A second 909 beside the factory kit.
            let mut piano = Piano::<1>::new();
            let mut tap = |key: u8, track: &mut Track| {
                piano.press(channel, assignment, note(53 + key, 127));
                piano.release(53 + key); // Both edges can precede the next panel snapshot.
                piano.pads[i].apply(track);
            };
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let mut mixer = Mixer::DRY;
            mixer.0[i].level = 0;
            instrument.set_mixer(mixer);
            tap(1, &mut parts[i]); // Black key, outside the six pads.
            instrument.render(parts, &mut buses)?;
            assert_eq!(instrument.drums[i], [Off; 6]);

            for key in [0, 2, 4, 6, 7, 9] {
                tap(key, &mut parts[i]);
            }
            assert_eq!(
                *instrument.render(parts, &mut buses)?,
                [I24::default(); 128]
            );
            assert!(
                channel
                    .scope_samples(Part::Tr909, View::Scope, &buses)
                    .iter()
                    .any(|&s| s != 0)
            );
            assert_eq!(
                channel.scope_samples(Part::Tr909, View::Fx, &buses),
                channel.scope_samples(Part::Tr909, View::Scope, &buses)
            );
            assert_eq!(
                instrument.drums[i],
                [Strike, Strike, Strike, Off, Strike, Strike]
            );
            assert_eq!(instrument.drums[Channel::Four.index()], [Off; 6]);
            for _ in 0..24 {
                instrument.render(parts, &mut buses)?;
            }
            assert_eq!(instrument.drums[i], [Tail, Tail, Tail, Off, Tail, Tail]);
            tap(6, &mut parts[i]); // Closed hat immediately chokes open hat.
            tap(4, &mut parts[i]); // Retrigger an already-ringing clap.
            instrument.render(parts, &mut buses)?;
            assert_eq!(instrument.drums[i], [Tail, Tail, Strike, Strike, Off, Tail]);
            for _ in 0..350 {
                instrument.render(parts, &mut buses)?;
            }
            assert_eq!(instrument.drums[i], [Off; 6]);
            assert_eq!(
                channel.scope_samples(Part::Tr909, View::Scope, &buses),
                [0; 128]
            );
            Ok(())
        })
    }

    #[test]
    fn transport_plays_the_drum_bus_alongside_a_held_synth_note() -> Result<(), Error> {
        with_instrument(44_100, |instrument| {
            instrument.set_fx(Fx {
                dynamics_enabled: false,
                ..Fx::INITIAL
            });
            let mut parts = Track::TEST_TRACKS;
            instrument.sequences = [false, false, false, true];
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let silence = instrument.render(parts, &mut buses)?.map(I24::inner);
            assert_eq!(silence, [0; 128]);
            assert_eq!(
                instrument.position.map(|position| position.beat_phase),
                None
            );
            instrument.transport.toggle();
            let beat = *instrument.render(parts, &mut buses)?;
            assert_eq!(
                instrument.position.map(|position| position.beat_phase),
                Some(1)
            );
            assert_eq!(
                beat.map(I24::inner),
                buses[Channel::Four.source_bus()]
                    .map(|s| (s.inner() >> DRY_HEADROOM) << DRY_HEADROOM)
            );
            assert_eq!(instrument.drums[3][Drum::Kick as usize], DrumLamp::Strike);
            assert!(beat.iter().any(|s| s.inner() != 0));
            parts[0].voice.gate.note = Some(note(69, 96));
            instrument.render(parts, &mut buses)?;
            assert_ne!(buses[MASTER_BUS], buses[Channel::Four.source_bus()]);
            instrument.transport.toggle();
            let tail = *instrument.render(parts, &mut buses)?;
            assert_eq!(
                instrument.position.map(|position| position.beat_phase),
                None
            );
            assert_eq!(buses[Channel::Four.source_bus()], [I24::default(); 128]);
            assert_eq!(instrument.drums[3], [DrumLamp::Off; 6]);
            assert_eq!(
                tail.map(I24::inner),
                buses[DRY_BUS].map(|s| s.inner() << DRY_HEADROOM)
            );
            assert!(tail.iter().any(|s| s.inner() != 0));
            Ok(())
        })
    }

    #[test]
    fn live_bass_takeover_preserves_both_sends_and_stop_preserves_the_live_key() -> Result<(), Error>
    {
        with_instrument(44_100, |instrument| {
            let mut parts = Track::rack(Navigation::SYNTH_RACK.rack.assignments);
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let mut mixer = Mixer::DRY;
            mixer.0[2].level = 64;
            mixer.0[2].reverb = 128;
            mixer.0[2].delay = 64;
            instrument.set_mixer(mixer);
            let check_sends = |buses: &[[I24; 128]; BUS_COUNT]| {
                let post = buses[BASS_INSERT].map(|s| s.inner() >> 1);
                assert_eq!(
                    buses[DRY_BUS].map(I24::inner),
                    post.map(|x| x >> DRY_HEADROOM)
                );
                assert_eq!(buses[REVERB_SEND].map(I24::inner), post);
                assert_eq!(buses[DELAY_SEND].map(I24::inner), post.map(|x| x >> 1));
            };
            instrument.sequences = [false, false, true, false];
            instrument.transport.toggle();
            instrument.render(parts, &mut buses)?;
            let (channel, controls) = instrument
                .bass_automation(Channel::Three)
                .expect("factory bass has automation on the downbeat");
            assert_eq!(channel, Channel::Three);
            assert_eq!(
                [74, 71, 17].map(|cc| controls.get(cc)),
                [Some(28), Some(97), Some(42)]
            );
            assert_eq!(instrument.bass_automation(Channel::One), None);
            check_sends(&buses);
            let pitch = instrument.events[2]
                .iter()
                .find_map(|event| match event.message {
                    Message::Bass(BassMessage::NoteOn { note, .. }) => Some(note),
                    _ => None,
                })
                .expect("the factory bass starts on the downbeat");

            parts[2].bass.turn_knobs([2, -3, 0, 0]);
            parts[2].voice.gate = Gate {
                note: Some(note(pitch, 110)),
                phrase: 1,
            };
            instrument.render(parts, &mut buses)?;
            assert_eq!(instrument.bass_automation(Channel::Three), None);
            check_sends(&buses);
            let events = &instrument.events[2];
            assert_eq!(
                events[0].message,
                Message::Bass(BassMessage::NoteOff(pitch))
            );
            assert!(matches!(events.last().expect("live strike").message,
                Message::Bass(BassMessage::NoteOn { note, slide: false, .. }) if note == pitch));
            for message in parts[2].bass.automation_reset() {
                assert!(
                    events
                        .iter()
                        .any(|event| event.message == Message::Bass(message))
                );
            }

            instrument.transport.toggle();
            // The fader silences dry and both sends without stopping a held
            // live voice. Its earlier effect returns retain their own tails.
            mixer.0[2].level = 0;
            instrument.set_mixer(mixer);
            instrument.render(parts, &mut buses)?;
            assert!(instrument.events[2].is_empty());
            assert!(
                buses[DRY_BUS..=DELAY_SEND]
                    .iter()
                    .flatten()
                    .all(|sample| sample.inner() == 0)
            );
            assert!(
                buses[Channel::Three.source_bus()]
                    .iter()
                    .any(|sample| sample.inner() != 0)
            );
            parts[2].voice.gate.note = None;
            instrument.render(parts, &mut buses)?;
            assert_eq!(
                instrument.events[2].as_slice(),
                &[at(BassMessage::NoteOff(pitch))]
            );
            Ok(())
        })
    }

    #[test]
    fn scope_sel_mutes_the_focused_pattern_and_keeps_the_keyboard_live() -> Result<(), Error> {
        with_instrument(44_100, |instrument| {
            let mut keys = Keyboard::<1>::new();
            let mut seq = Sequencer::INITIAL;
            let mut sel = crate::panel::SelButton::default();
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let channel = Channel::Three;
            let i = channel.index();
            keys.nav.focus = channel;
            assert_ne!(seq.channel, channel);
            instrument.transport.toggle();
            instrument.render(keys.tracks, &mut buses)?;
            assert!(instrument.bass_automation(channel).is_some());

            let mut tap = |nav: &mut Navigation, seq: &mut Sequencer| {
                assert!(!sel.scope(nav, seq, false, true, true, 0));
                assert!(!sel.scope(nav, seq, false, false, false, 1));
            };
            tap(&mut keys.nav, &mut seq);
            assert_eq!(seq.enabled, [true, true, false, true]);
            instrument.sequences = seq.enabled;
            instrument.render(keys.tracks, &mut buses)?;
            assert!(instrument.events[i].contains(&at(BassMessage::NoteOff(38))));
            assert!(instrument.bass_automation(channel).is_none());

            // At 122 BPM, 48 blocks of 128 frames span just over one sixteenth.
            // Let a step pass with a held key and another with no key down.
            keys.press(note(65, 100));
            let live = keys.tracks[i].voice.sounding().expect("live key");
            instrument.render(keys.tracks, &mut buses)?;
            assert!(instrument.events[i].contains(&at(BassMessage::note_on(live, false))));
            assert!(buses[channel.source_bus()].iter().any(|s| s.inner() != 0));
            for _ in 0..48 {
                instrument.render(keys.tracks, &mut buses)?;
                assert!(instrument.events[i].is_empty());
            }
            keys.release(65);
            instrument.render(keys.tracks, &mut buses)?;
            assert!(instrument.events[i].contains(&at(BassMessage::NoteOff(live.number))));
            for _ in 0..48 {
                instrument.render(keys.tracks, &mut buses)?;
                assert!(instrument.events[i].is_empty());
            }
            tap(&mut keys.nav, &mut seq);
            instrument.sequences = seq.enabled;
            instrument.render(keys.tracks, &mut buses)?;
            assert!(instrument.bass_automation(channel).is_some());
            assert_eq!(instrument.position.expect("still playing").step, 2);
            Ok(())
        })
    }

    #[test]
    fn muting_the_bass_restores_edited_panel_values_without_stopping_other_tracks()
    -> Result<(), Error> {
        with_instrument(44_100, |instrument| {
            let mut parts = Track::rack(Navigation::SYNTH_RACK.rack.assignments);
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            instrument.transport.toggle();
            instrument.render(parts, &mut buses)?;
            parts[2].bass.turn_knobs([4, -6, 0, 0]);
            instrument.render(parts, &mut buses)?;
            assert!(instrument.bass_automation(Channel::Three).is_some());
            instrument.sequences[2] = false;
            instrument.render(parts, &mut buses)?;
            assert!(instrument.bass_automation(Channel::Three).is_none());
            assert!(instrument.position.is_some());
            for message in parts[2].bass.automation_reset() {
                assert!(
                    instrument.events[2]
                        .iter()
                        .any(|event| event.message == Message::Bass(message))
                );
            }
            assert!(
                buses[Channel::Four.source_bus()]
                    .iter()
                    .any(|sample| sample.inner() != 0)
            );
            Ok(())
        })
    }

    #[test]
    fn changing_routes_preserves_the_sounding_oscillators_phase() -> Result<(), Error> {
        with_instrument(1760, |instrument| {
            instrument.set_fx(FX_WITHOUT_DYNAMICS);
            let mut buses = [[I24::default(); 3]; BUS_COUNT];
            let mut parts = Track::TEST_TRACKS;
            parts[0].voice.gate.note = Some(note(69, 80));
            assert_eq!(parts[0].voice.note_name(), *b"A4  ");
            let dry = instrument.render(parts, &mut buses)?.map(I24::inner);
            assert_eq!(dry[0], 0);
            assert!(dry[1] > 0);
            instrument.set_half_gain(true)?;
            let half = instrument.render(parts, &mut buses)?.map(I24::inner);
            assert!(half[0] < 0);
            assert_eq!(
                half,
                buses[Channel::One.source_bus()]
                    .map(|s| (s.inner() >> DRY_HEADROOM) << (DRY_HEADROOM - 1))
            );
            Ok(())
        })
    }

    #[test]
    fn dac_and_usb_preserve_q23_rails_and_single_steps() {
        // A conversion to full-width PCM32 would turn a one-step change
        // into 256. Use opposite channel order to catch swapped planes too.
        const EXPECTED: [[i32; 2]; 5] = [
            [-8_388_608, 8_388_607],
            [-1, 1],
            [0, 0],
            [1, -1],
            [8_388_607, -8_388_608],
        ];
        let mut buses = [[I24::SILENCE; 5]; BUS_COUNT];
        let [left, right] = routing(false).outputs;
        buses[usize::from(left)] = EXPECTED.map(|[l, _]| I24::from_pcm_i32(l));
        buses[usize::from(right)] = EXPECTED.map(|[_, r]| I24::from_pcm_i32(r));

        let mut dac = [[0; 2]; 5];
        write_master(&buses, false, &mut dac);
        assert_eq!(dac, EXPECTED);
        let mut usb = Vec::<[i32; 2], 5>::new();
        capture_master(&buses, false, |batch| {
            usb.extend_from_slice(batch).expect("five frames");
            batch.len()
        });
        assert_eq!(usb.as_slice(), EXPECTED);
    }

    #[test]
    fn usb_capture_preserves_stereo_and_stops_at_the_fifo_limit() {
        const N: usize = fm1_audio::OUTPUT_FRAMES;
        let mut buses = [[I24::default(); N]; BUS_COUNT];
        for (plane, start) in buses[MASTER_BUS..]
            .iter_mut()
            .zip([1000, -2000, 500, -1000])
        {
            for (sample, value) in plane.iter_mut().zip(start..) {
                *sample = I24::new_unchecked(value);
            }
        }

        for (half_gain, first) in [(false, [1000, -2000]), (true, [500, -1000])] {
            let mut expected = [[0; 2]; N];
            write_master(&buses, half_gain, &mut expected);
            assert_eq!(expected[0], first);
            for room in [0_usize, 1, 17, N - 1, N] {
                let mut captured = Vec::<[i32; 2], N>::new();
                let mut short_write = false;
                capture_master(&buses, half_gain, |batch| {
                    assert!(!short_write, "a dropped suffix must never be retried");
                    if room == 0 {
                        assert_eq!(batch.len(), 1, "probe a closed FIFO with one frame");
                    }
                    let n = room.saturating_sub(captured.len()).min(batch.len());
                    captured.extend_from_slice(&batch[..n]).expect("one half");
                    short_write = n < batch.len();
                    n
                });
                assert_eq!(captured.as_slice(), &expected[..room]);
            }
        }
    }

    #[test]
    fn both_voices_reach_the_mix_and_releasing_one_preserves_the_other() -> Result<(), Error> {
        with_instrument(44_100, |instrument| {
            instrument.set_fx(FX_WITHOUT_DYNAMICS);
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let mut parts = Track::TEST_TRACKS;
            let mut keys = Keyboard::<2>::new();
            let sync = |parts: &mut [Track; CHANNELS], keys: &Keyboard<2>| *parts = keys.tracks;
            keys.press(note(69, 84));
            sync(&mut parts, &keys);
            instrument.render(parts, &mut buses)?;
            assert_eq!(buses[Channel::Three.source_bus()].map(I24::inner), [0; 128]);
            keys.nav.focus = Channel::Three;
            keys.press(note(53, 110));
            sync(&mut parts, &keys);
            for half in [false, true] {
                instrument.set_half_gain(half)?;
                let mix = instrument.render(parts, &mut buses)?.map(I24::inner);
                let mut stereo = [[0; 2]; 128];
                write_master(&buses, half, &mut stereo);
                assert_eq!(stereo, mix.map(|sample| [sample; 2]));
                let mono = &buses[Channel::One.source_bus()];
                let bass = &buses[BASS_INSERT];
                assert!(mono.iter().any(|s| s.inner() != 0));
                assert!(bass.iter().any(|s| s.inner() != 0));
                for i in 0..mix.len() {
                    let bass_fader = bass[i].inner();
                    let dry = (mono[i].inner() + bass_fader).clamp(-(1 << 23), (1 << 23) - 1);
                    assert_eq!(
                        mix[i],
                        ((dry >> DRY_HEADROOM) << DRY_HEADROOM) >> u8::from(half)
                    );
                }
            }
            keys.release(69);
            sync(&mut parts, &keys);
            instrument.render(parts, &mut buses)?;
            assert!(
                buses[Channel::One.source_bus()]
                    .iter()
                    .any(|s| s.inner() != 0)
            );
            // The mono's 125 ms release continues while the 303 key is held.
            for _ in 0..44 {
                instrument.render(parts, &mut buses)?;
            }
            assert_eq!(buses[Channel::One.source_bus()].map(I24::inner), [0; 128]);
            assert!(
                buses[Channel::Three.source_bus()]
                    .iter()
                    .any(|s| s.inner() != 0)
            );
            keys.nav.focus = Channel::One;
            keys.release(53);
            sync(&mut parts, &keys);
            instrument.render(parts, &mut buses)?;
            assert!(
                buses[Channel::Three.source_bus()]
                    .iter()
                    .any(|s| s.inner() != 0)
            );
            for _ in 0..60 {
                instrument.render(parts, &mut buses)?;
            }
            assert!(
                buses[Channel::Three.source_bus()]
                    .iter()
                    .all(|s| s.inner().abs() <= 1)
            );
            Ok(())
        })
    }

    #[test]
    fn all_four_303_encoders_sweep_on_the_scope_and_fine_tune_in_env() {
        let mut track = Track::factory(Channel::One, Assignment::new(Part::Bass));
        let readouts = |track: &Track| {
            [Knob::Cutoff, Knob::Resonance, Knob::EnvMod, Knob::Decay]
                .map(|knob| track.bass.readout(knob).1)
        };
        assert_eq!(readouts(&track), [315, 82, 36, 330]);
        track.edit_panel(View::Scope, 0, [1; 4], false);
        assert_eq!(readouts(&track), [397, 87, 40, 430]);
        track.edit_panel(View::Scope, 0, [-1; 4], false);
        assert_eq!(readouts(&track), [315, 82, 36, 330]);
        track.edit_panel(View::Envelope, 0, [1; 4], false);
        assert_eq!(readouts(&track), [354, 83, 37, 340]);
    }

    #[test]
    fn dedicated_303_knobs_leave_algorithm_on_overdrive_until_home() -> Result<(), Error> {
        let mut nav = Navigation::INITIAL;
        let mut track = Track::new(nav.rack.assignments[0]);
        track.voice.gate.note = Some(note(53, 100));
        nav.turn(1, 0);
        assert_eq!(nav.bass_knob(), Some(Knob::Overdrive));

        for (algorithm, knobs) in [
            (1, [1, 0, 0, 0]),
            (0, [0, 1, 0, 0]),
            (1, [0; 4]),
            (0, [0, 0, 1, 1]),
            (1, [0; 4]),
        ] {
            let before = track;
            nav.turn_algorithm(algorithm);
            track.edit_instrument(&nav, 0, algorithm, knobs, false);
            let events = track.events(Some(&before))?;
            for (knob, delta) in [
                (Knob::Overdrive, algorithm),
                (Knob::Cutoff, knobs[0]),
                (Knob::Resonance, knobs[1]),
                (Knob::EnvMod, knobs[2]),
                (Knob::Decay, knobs[3]),
            ] {
                let value = track.bass.detent(knob);
                assert_eq!(value != before.bass.detent(knob), delta != 0);
                assert_eq!(events.contains(&at(knob.message(value))), delta != 0);
            }
            assert_eq!(nav.bass_knob(), Some(Knob::Overdrive));
            assert_eq!(nav.bass_presets[0], PresetSelection::FIRST);
        }
        assert_eq!(track.bass.detent(Knob::Overdrive), 3);
        nav.press(crate::panel::PageButton::Home);
        nav.turn_algorithm(1);
        track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
        track.edit_instrument(&nav, 0, 1, [0; 4], false);
        assert_eq!(nav.bass_control(), None);
        assert_eq!(track.bass, PRESETS[1].controls);
        Ok(())
    }

    #[test]
    fn algorithm_edits_each_303_control_then_home_returns_to_presets() -> Result<(), Error> {
        let mut nav = Navigation::INITIAL;
        let mut track = Track::new(nav.rack.assignments[0]);
        track.voice.gate.note = Some(note(53, 100));
        for (control, message) in [
            (
                Control::Knob(Knob::Overdrive),
                BassMessage::Overdrive(1.0 / 36.0),
            ),
            (
                Control::Knob(Knob::Attack),
                BassMessage::AttackSeconds(0.002),
            ),
            (
                Control::Muffler,
                BassMessage::Muffler(wavegraph_303::Muffler::One),
            ),
            (
                Control::Waveform,
                BassMessage::Waveform(wavegraph_303::Waveform::Square),
            ),
            (
                Control::Knob(Knob::Tuning),
                BassMessage::TuningSemitones(0.1),
            ),
            (Control::Knob(Knob::Cutoff), BassMessage::CutoffHz(561.0)),
            (Control::Knob(Knob::Resonance), BassMessage::Resonance(0.51)),
            (
                Control::Knob(Knob::EnvMod),
                BassMessage::EnvOctaves(25.0 / 12.0),
            ),
            (Control::Knob(Knob::Decay), BassMessage::DecaySeconds(0.61)),
            (Control::Knob(Knob::Accent), BassMessage::Accent(0.51)),
        ] {
            let before = track;
            nav.turn(1, 0);
            track.edit_panel(nav.view, 1, [0; 4], false);
            assert_eq!(nav.bass_control(), Some(control));
            assert!(track.events(Some(&before))?.is_empty());
            nav.turn_algorithm(1);
            track.turn_algorithm(nav.view, nav.bass_control(), 1);
            assert_eq!(nav.bass_presets[0], PresetSelection::FIRST);
            assert_eq!(track.events(Some(&before))?.as_slice(), &[at(message)]);
        }
        let before = track;
        track.edit_panel(nav.view, 0, [1, 2, 3, 4], false);
        assert_eq!(
            track.events(Some(&before))?.as_slice(),
            &[
                at(BassMessage::CutoffHz(707.0)),
                at(BassMessage::Resonance(0.61)),
                at(BassMessage::EnvOctaves(3.0)),
                at(BassMessage::DecaySeconds(1.0)),
            ]
        );
        assert_eq!(nav.bass_knob(), Some(Knob::Accent));
        track.turn_algorithm(nav.view, nav.bass_control(), -1);
        assert_eq!(track.bass.detent(Knob::Accent), 50);
        let before = track;
        nav.press(crate::panel::PageButton::Home);
        nav.turn_algorithm(1);
        track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
        track.turn_algorithm(nav.view, nav.bass_control(), 1);
        assert_eq!(track.bass, PRESETS[1].controls);
        assert_eq!(track.bass_preset.index, 1);
        assert_eq!(track.voice, before.voice);
        assert_eq!(track.inserts, PRESETS[1].inserts);
        Ok(())
    }

    #[test]
    #[allow(clippy::arithmetic_side_effects)]
    fn pump_panel_routes_only_its_overdrive_through_the_stereo_master() -> Result<(), Error> {
        const RATE: u32 = 12_000;
        for selected in Channel::ALL {
            with_instrument(RATE, |instrument| {
                let mut parts = Track::rack([Assignment::new(Part::Bass); CHANNELS]);
                let i = selected.index();
                let mut preset = parts[i].bass_preset;
                preset.turn(2 - i8::try_from(preset.index).expect("small preset bank"));
                let patch = PRESETS[usize::from(preset.index)];
                parts[i].sync_panel(preset, patch.inserts.map(Insert::kind));
                parts[i].voice.gate.note = Some(note(41, 120));
                let mut mixer = Mixer::DRY;
                mixer.0[i].level = 0;
                instrument.set_mixer(mixer);
                instrument.set_fx(FX_WITHOUT_DYNAMICS);
                instrument.transport.bpm = 144;
                let mut buses = [[I24::default(); 128]; BUS_COUNT];
                for block in 0..5 {
                    instrument.render(parts, &mut buses)?;
                    if block == 0 {
                        assert!(
                            instrument.events[i].contains(&at(BassMessage::Waveform(
                                wavegraph_303::Waveform::Square
                            )))
                        );
                    }
                    assert!(buses[MASTER_BUS].iter().all(|s| s.inner() == 0));
                    assert_eq!(buses[MASTER_BUS], buses[MASTER_BUS + 1]);
                }
                mixer.0[i].level = 128;
                mixer.0[i].enabled = false;
                instrument.set_mixer(mixer);
                instrument.render(parts, &mut buses)?;
                assert_eq!(instrument.acid_levels[i], 0);
                assert!(buses[MASTER_BUS].iter().all(|s| s.inner() == 0));
                assert_eq!(buses[MASTER_BUS], buses[MASTER_BUS + 1]);
                mixer.0[i].enabled = true;
                instrument.set_mixer(mixer);
                instrument.render(parts, &mut buses)?;
                assert_eq!(instrument.acid_levels[i], 128);
                assert_eq!(buses[MASTER_BUS], buses[MASTER_BUS + 1]);
                assert!(buses[MASTER_BUS].iter().any(|s| s.inner() != 0));
                // A key release ends the source. The filtered echo and plate ring out.
                parts[i].voice.gate.note = None;
                let mut stereo_tail = false;
                for block in 0..35 {
                    if block == 18 {
                        instrument.set_half_gain(true)?;
                    }
                    instrument.render(parts, &mut buses)?;
                    let mut hardware = [[0; 2]; 128];
                    write_master(&buses, instrument.half_gain, &mut hardware);
                    if block > 18 && hardware.iter().any(|[l, r]| (l - r).abs() > 128) {
                        stereo_tail = true;
                    }
                }
                assert!(
                    stereo_tail,
                    "strip {i} should have a stereo eighth-note repeat"
                );
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn shared_reverb_has_independent_sends_and_preserves_dry_audio() -> Result<(), Error> {
        with_instrument(44_100, |instrument| {
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let mut parts = Track::TEST_TRACKS;
            parts[0].voice.gate.note = Some(note(69, 110));
            instrument.set_mixer(Mixer::INITIAL);
            let mut fx = FX_WITHOUT_DYNAMICS;
            instrument.set_fx(fx);
            let mut audible_wet = false;
            for _ in 0..30 {
                instrument.render(parts, &mut buses)?;
                audible_wet |= buses[REVERB_RETURN]
                    .iter()
                    .any(|sample| sample.inner() != 0);
            }
            assert!(audible_wet, "shared send must reach the reverb tank");
            fx.reverb.enabled = false;
            instrument.set_fx(fx);
            instrument.render(parts, &mut buses)?;
            assert!(
                buses[REVERB_RETURN]
                    .iter()
                    .all(|sample| sample.inner() == 0)
            );
            assert_eq!(
                buses[MASTER_BUS].map(I24::inner),
                buses[DRY_BUS].map(|s| s.inner() << DRY_HEADROOM),
                "muting FX preserves dry output"
            );
            Ok(())
        })
    }

    #[test]
    fn compressor_panel_selects_the_named_pre_fader_signal() -> Result<(), Error> {
        use crate::fx::KeySource::{Bass, Kick, Kit, Mono, Wavetable as WaveKeySource};
        for (turn, key, detector_bus) in [
            (-1, Bass, Channel::Three.source_bus()),
            (0, Kick, Channel::Four.source_bus() + 1),
            (1, Kit, Channel::Four.source_bus()),
            (2, WaveKeySource, Channel::Two.source_bus()),
            (3, Mono, Channel::One.source_bus()),
        ] {
            with_instrument(44_118, |instrument| {
                let mut parts = Track::rack(Navigation::SYNTH_RACK.rack.assignments);
                parts[2].inserts = [Insert::Compressor(BassFx::INITIAL), Insert::None];
                parts[2].bass_fx().edit([turn, 25, 4, 0], false);
                let fx = *parts[2].bass_fx();
                assert_eq!(fx.key, key);
                assert_eq!((fx.depth, fx.split_hz), (100, 200));
                assert!(fx.enabled);
                let mut reference =
                    SidechainDucker::<2>::new(44_118, 32, 176).expect("valid insert");
                let mut buses = [[I24::default(); 128]; BUS_COUNT];
                parts[0].voice.gate.note = Some(note(72, 120));
                let mut mixer = Mixer::DRY;
                for channel in [Channel::One, Channel::Two, Channel::Four] {
                    mixer.0[channel.index()].level = 0;
                }
                instrument.set_mixer(mixer);
                instrument.transport.toggle();
                let mut detector_sounded = false;
                for block in 0..220 {
                    instrument.render(parts, &mut buses)?;
                    detector_sounded |= buses[detector_bus].iter().any(|s| s.inner() != 0);
                    let set_corner = [Event {
                        frame: 0,
                        port: 0,
                        message: FxMessage::SidechainHz(200),
                    }];
                    let mut expected = [I24::default(); 128];
                    reference.process(&mut ProcessContext {
                        frames: 128,
                        inputs: &[&buses[Channel::Three.source_bus()], &buses[detector_bus]],
                        outputs: &mut [&mut expected],
                        events: if block == 0 { &set_corner } else { &[] },
                        emit: &mut Err,
                    });
                    assert_eq!(buses[BASS_INSERT], expected);
                    assert_eq!(
                        buses[DRY_BUS].map(I24::inner),
                        expected.map(|s| s.inner() >> DRY_HEADROOM)
                    );
                }
                assert!(detector_sounded);
                parts[2].bass_fx().edit([0; 4], true);
                assert!(!parts[2].bass_fx().enabled);
                instrument.render(parts, &mut buses)?;
                assert_eq!(
                    &buses[BASS_INSERT][64..],
                    &buses[Channel::Three.source_bus()][64..]
                );
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn two_reassigned_kits_key_both_bass_inserts_pre_fader() -> Result<(), Error> {
        with_instrument(44_118, |instrument| {
            let mut tracks = Track::rack(
                [Part::Tr909, Part::Bass, Part::Bass, Part::Tr909].map(Assignment::new),
            );
            tracks[1].inserts = [Insert::Compressor(BassFx::INITIAL), Insert::None];
            tracks[2].inserts = [Insert::Compressor(BassFx::INITIAL), Insert::None];
            let mut mixer = Mixer::DRY;
            mixer.0[0].level = 0;
            mixer.0[3].level = 0;
            instrument.set_mixer(mixer);
            tracks[1].voice.gate.note = Some(note(43, 100));
            tracks[2].voice.gate.note = Some(note(55, 100));

            let mut reference =
                [SidechainDucker::<2>::new(44_118, 32, 176).expect("valid insert"); 2];
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            for (block, kit) in [0, 3, 3].into_iter().enumerate() {
                tracks[kit]
                    .drum_hits_mut()
                    .expect("kit")
                    .midi
                    .push(Drum::Kick, 127);
                if block == 2 {
                    // Removing a ringing kit removes it from the key immediately.
                    tracks[0] = Track::factory(Channel::One, Assignment::new(Part::Wavetable));
                }
                instrument.render(tracks, &mut buses)?;
                let first = &buses[Channel::One.source_bus() + 1];
                let last = &buses[Channel::Four.source_bus() + 1];
                let key: [_; 128] = core::array::from_fn(|i| {
                    I24::new_unchecked(
                        (first[i].inner() + last[i].inner()).clamp(-(1 << 23), (1 << 23) - 1),
                    )
                });
                assert!(key.iter().any(|s| s.inner() != 0));
                if block == 2 {
                    assert_eq!(first, &[I24::default(); 128]);
                }
                let controls = [
                    Event {
                        frame: 0,
                        port: 0,
                        message: FxMessage::SidechainDepth(BassFx::INITIAL.depth),
                    },
                    Event {
                        frame: 0,
                        port: 0,
                        message: FxMessage::SidechainHz(BassFx::INITIAL.split_hz),
                    },
                ];
                for (channel, ducker) in [Channel::Two, Channel::Three]
                    .into_iter()
                    .zip(&mut reference)
                {
                    let mut expected = [I24::default(); 128];
                    ducker.process(&mut ProcessContext {
                        frames: 128,
                        inputs: &[&buses[channel.source_bus()], &key],
                        outputs: &mut [&mut expected],
                        events: if block == 0 { &controls } else { &[] },
                        emit: &mut Err,
                    });
                    assert!(expected.iter().any(|s| s.inner() != 0));
                    assert_eq!(buses[STRIP_BUS + channel.index()], expected);
                }
            }
            Ok(())
        })
    }

    #[test]
    fn factory_shape_gesture_follows_only_the_upper_303_and_releases_on_mute() -> Result<(), Error>
    {
        use wavegraph_fx::Saturator;
        with_instrument(44_118, |instrument| {
            let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
            assert_eq!(tracks[2].inserts, [Insert::None; 2]);
            assert_eq!(tracks[3].inserts, [Insert::None; 2]);
            tracks[1].inserts[0].edit([0, 0, 0, 12], false);
            let mut refs = [Saturator::new(); 2];
            let mut duckers =
                [SidechainDucker::<2>::new(44_118, 32, 176).expect("valid insert"); 2];
            let setup =
                [FxMessage::SidechainDepth(75), FxMessage::SidechainHz(180)].map(|message| Event {
                    frame: 0,
                    port: 0,
                    message,
                });
            let mut changes = Vec::<u8, 8>::new();
            let mut muted_once = false;
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            instrument.transport.toggle();
            for block in 0..2713 {
                // one four-bar loop at 122 BPM
                instrument.render_with_midi(&tracks, true, &mut buses, |_, e| {
                    assert!(!matches!(e.message, MidiMessage::Control(20, _)));
                })?;
                for (i, reference) in refs.iter_mut().enumerate() {
                    let c = Channel::ALL[i];
                    let offset = instrument
                        .bass_automation(c)
                        .map_or(0, |(_, a)| a.shape_offset);
                    if i == 0 {
                        assert_eq!(offset, 0);
                    } else {
                        if changes.last() != Some(&offset) {
                            changes.push(offset).map_err(|_| Error::Capacity)?;
                        }
                        instrument.sequences[i] = offset != 128 || muted_once;
                        muted_once |= offset == 128;
                    }
                    let Insert::Saturator(mut fx) = tracks[i].inserts[0] else {
                        return Err(Error::Object);
                    };
                    fx.shape = fx.shape.saturating_add(offset).min(128);
                    reference.set_controls(fx);
                    let saturated = buses[c.source_bus()].map(|sample| reference.tick(sample));
                    let mut expected = [I24::default(); 128];
                    duckers[i].process(&mut ProcessContext {
                        frames: 128,
                        inputs: &[&saturated, &buses[Channel::Four.source_bus() + 1]],
                        outputs: &mut [&mut expected],
                        events: if block == 0 { &setup } else { &[] },
                        emit: &mut Err,
                    });
                    assert_eq!(buses[STRIP_BUS + i], expected);
                }
            }
            assert_eq!(changes.as_slice(), &[0, 48, 97, 128, 0, 128, 48, 0]);
            Ok(())
        })
    }

    #[test]
    fn each_303_keeps_its_own_key_depth_and_bypass() -> Result<(), Error> {
        use crate::fx::KeySource;
        with_instrument(44_118, |instrument| {
            let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
            tracks[0].inserts = [Insert::Compressor(BassFx::INITIAL), Insert::None];
            tracks[1].inserts = [Insert::Compressor(BassFx::INITIAL), Insert::None];
            tracks[0].bass_fx().edit([0, 25, 0, 0], true);
            tracks[1].bass_fx().key = KeySource::Kick808;
            tracks[1].voice.gate.note = Some(note(48, 120));
            tracks[0].voice.gate.note = Some(note(36, 120));
            tracks[2]
                .drum_hits_mut()
                .expect("kit")
                .midi
                .push(Drum::Kick, 127);
            let mut reference =
                SidechainDucker::<2>::new(44_118, 32, 176).expect("insert settings");
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let fx = *tracks[1].bass_fx();
            let controls = [
                FxMessage::SidechainDepth(fx.depth),
                FxMessage::SidechainHz(fx.split_hz),
            ]
            .map(|message| Event {
                frame: 0,
                port: 0,
                message,
            });
            for block in 0..16 {
                instrument.render(tracks, &mut buses)?;
                let mut expected = [I24::default(); 128];
                reference.process(&mut ProcessContext {
                    frames: 128,
                    inputs: &[&buses[2], &buses[5]],
                    outputs: &mut [&mut expected],
                    events: if block == 0 { &controls } else { &[] },
                    emit: &mut Err,
                });
                assert_eq!(buses[STRIP_BUS + 1], expected);
                assert_eq!(
                    Channel::Two.scope_samples(Part::Bass, View::Fx, &buses),
                    expected.map(|s| s.inner() >> 3)
                );
                assert_eq!(buses[STRIP_BUS][64..], buses[0][64..]);
            }
            assert_ne!(buses[STRIP_BUS + 1], buses[2]);
            Ok(())
        })
    }

    #[test]
    fn boosted_dry_and_both_returns_cancel_before_the_master_quantizes() {
        let full = 1 << 23;
        let mut strips = FxMixer(
            ChannelMixer::new()
                .with_boost()
                .with_dry_headroom(DRY_HEADROOM),
        );
        let mut mix = [[I24::default()]; 3];
        let hot = [I24::new_unchecked(full / 2)];
        let silent = [I24::default()];
        let boosts = [0, 1].map(|track| at(MixerMessage::Level { track, level: 192 }));
        strips.process(&mut ProcessContext {
            frames: 1,
            inputs: &[&hot, &hot, &silent, &silent],
            outputs: &mut mix.each_mut().map(|bus| &mut bus[..]),
            events: &boosts,
            emit: &mut Err,
        });
        assert_eq!(mix[0][0].inner() << DRY_HEADROOM, full * 3 / 2);
        let mut echo_storage = vec![0; 17_650];
        let mut plate_storage = vec![0.0; crate::bass::space::plate_samples(44_118)];
        let mut master = Master::new(
            44_118,
            &mut echo_storage,
            &mut plate_storage,
            crate::simd::Kernels::detect(),
        );
        let mut right = silent;
        let mut output = silent;
        let returns = [
            I24::new_unchecked(-full * 3 / 4),
            I24::new_unchecked(-full / 2),
        ];
        master.process(&mut ProcessContext {
            frames: 1,
            inputs: &[
                &mix[0],
                &returns[..1],
                &returns[1..],
                &silent,
                &silent,
                &silent,
                &silent,
            ],
            outputs: &mut [&mut output, &mut right],
            events: &[],
            emit: &mut Err,
        });
        assert_eq!(output[0].inner(), full / 4);
    }

    #[test]
    fn the_logo_cue_feeds_the_master_limiter_and_expires_after_one_block() -> Result<(), Error> {
        use wavegraph_fx::Dynamics;
        with_instrument(44_118, |instrument| {
            let tracks = Track::TEST_TRACKS;
            let mut fx = Fx::INITIAL;
            fx.dynamics = Dynamics {
                threshold_db: 0,
                ratio_x2: 2,
                makeup_db: 12,
                ceiling_db: -12,
            };
            instrument.set_fx(fx);
            instrument.cue = Cue::test_peak();
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let y = instrument.render(tracks, &mut buses)?.map(I24::inner);
            assert!((y[0] - 2_107_123).abs() <= 2 && (y[1] + 2_107_123).abs() <= 2);
            assert_eq!(y[2..], [0; 126]);
            assert!(instrument.reduction > 0);
            assert_eq!(
                instrument.render(tracks, &mut buses)?.map(I24::inner),
                [0; 128]
            );
            Ok(())
        })
    }

    #[test]
    fn factory_rack_leaves_headroom_with_both_acid_sends_ringing() -> Result<(), Error> {
        with_instrument(44_118, |instrument| {
            let tracks = Track::rack(Navigation::INITIAL.rack.assignments);
            instrument.set_mixer(Mixer::INITIAL);
            instrument.transport.toggle();
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let mut energy = [0_i64; 6];
            let mut peak = 0;
            // Two four-bar loops include tails across the loop boundary.
            for _ in 0..5425 {
                instrument.render(tracks, &mut buses)?;
                for frame in 0..128 {
                    for (i, strip) in Mixer::INITIAL.0.iter().enumerate() {
                        let value = (i64::from(buses[STRIP_BUS + i][frame].inner())
                            * i64::from(strip.level))
                            >> 15;
                        energy[i] += value * value;
                    }
                    for (meter, bus) in [(4, REVERB_RETURN), (5, DELAY_RETURN)] {
                        energy[meter] += i64::from(buses[bus][frame].inner() >> 8).pow(2);
                    }
                    peak = peak.max(buses[MASTER_BUS][frame].inner().abs());
                }
            }
            let [bass, harmony, kit808, kit909, reverb, delay] = energy;
            // Upper voice and both returns stay audible beside the dry foundation.
            assert!(harmony > bass / 8 && kit808 > kit909 / 16);
            assert!(reverb > bass / 256 && delay > bass / 8);
            assert!(peak < 8_000_000, "full-gain master peak {peak}");
            Ok(())
        })
    }

    #[test]
    fn filter_auditions_on_the_shared_clock_and_leaves_other_strips_dry() -> Result<(), Error> {
        use wavegraph_fx::{FILTER_PATTERNS, FilterMode, PatternFilter};

        with_instrument(32_768, |rack| {
            let mut tracks = [Track::new(Assignment::new(Part::Mono)); CHANNELS];
            for track in &mut tracks {
                track.inserts = [Insert::None; INSERT_SLOTS];
                track.voice.gate.note = Some(note(69, 100));
            }
            let mut fx = Fx::INITIAL;
            fx.beats = wavegraph_fx::BeatDivision::from_ratio(1, 16).expect("sixteenth of a beat");
            fx.filters[0].pick.press_black(0);
            fx.filters[0].pick.toggle_step(1);
            let mut accents = FILTER_PATTERNS[0].accents;
            accents[1] = 127;
            fx.filters[0].pick.press_black(9);
            assert_eq!(fx.filters[0].pick.mode, FilterMode::BandPass);
            rack.sequences = [false; CHANNELS];
            rack.transport.bpm = 120;
            let mut reference = PatternFilter::new(32_768).expect("audio sample rate");
            rack.inspect_beat = Some((BeatEffect::Filter, Channel::One));
            reference.set_controls(fx.filters[0].controls());
            let mut buses = [[I24::default(); 37]; BUS_COUNT];
            let mut phase = 0u32;
            let mut last_step = None;
            for block in 0..40 {
                match block {
                    1 => {
                        // PLAY in cell zero must still sound a fresh downbeat.
                        rack.transport.toggle();
                        phase = 0;
                        last_step = None;
                    }
                    9 => {
                        // A different rhythm auditions immediately, partway through cell four.
                        fx.filters[0].pick.press_black(3);
                        accents = FILTER_PATTERNS[3].accents;
                        last_step = None;
                    }
                    12 => {
                        fx.filters[0].pick.toggle_step(8);
                        accents[8] = 0;
                    }
                    16 => rack.transport.toggle(),
                    20 => rack.transport.bpm = 60,
                    28 => {
                        rack.skip_frames(384, |_, _, _| {})?;
                        phase = phase.wrapping_add(384 << 21);
                        last_step = None;
                    }
                    _ => (),
                }
                rack.set_fx(fx);
                rack.render(tracks, &mut buses)?;
                let expected = buses[0].map(|sample| {
                    let step = (phase >> 28) as usize;
                    if last_step != Some(step) {
                        reference.trigger(accents[step]);
                        last_step = Some(step);
                    }
                    phase = phase.wrapping_add(if block < 20 { 1 << 22 } else { 1 << 21 });
                    reference.tick(sample)
                });
                assert_eq!(buses[SCOPE_BUS], expected);
                assert_eq!(buses[STRIP_BUS], expected, "block {block}");
                assert_eq!(Some(usize::from(rack.beat_step())), last_step);
                for channel in [Channel::Two, Channel::Three, Channel::Four] {
                    assert_eq!(
                        buses[STRIP_BUS + channel.index()],
                        buses[channel.source_bus()]
                    );
                }
            }
            // Disabling at a short block boundary must finish the 64-frame fade.
            fx.filters[0].pick.enabled = false;
            rack.set_fx(fx);
            rack.render(tracks, &mut buses)?;
            rack.render(tracks, &mut buses)?;
            assert_eq!(&buses[STRIP_BUS][27..], &buses[0][27..]);
            // Assignment, both inserts and every Beat FX change in the same block.
            fx.flanger_target = Some(Channel::Four);
            fx.beat_flanger.mix = 0;
            for (i, track) in tracks.iter_mut().enumerate() {
                track.assignment.generation += 1;
                fx.filters[i]
                    .pick
                    .press_black(u8::try_from(i).expect("one rhythm per strip"));
                fx.slicers[i].enabled = true;
                fx.slicers[i].depth = 0;
            }
            rack.set_fx(fx);
            rack.render(tracks, &mut buses)?;
            for channel in Channel::ALL {
                assert_ne!(
                    buses[STRIP_BUS + channel.index()],
                    buses[channel.source_bus()]
                );
            }
            Ok(())
        })
    }

    #[test]
    fn slicer_uses_the_displayed_cell_on_all_strips_and_restarts_on_play() -> Result<(), Error> {
        with_instrument(32_768, |rack| {
            let mut tracks = [Track::new(Assignment::new(Part::Mono)); CHANNELS];
            for track in &mut tracks {
                track.inserts = [Insert::None; INSERT_SLOTS];
                track.voice.gate.note = Some(note(69, 100));
            }
            let mut fx = Fx::INITIAL;
            fx.beats = wavegraph_fx::BeatDivision::from_ratio(1, 8).expect("eighth beat");
            fx.slicers.fill(SlicerControls {
                enabled: true,
                depth: 128,
            });
            fx.flanger_target = Some(Channel::Four);
            fx.beat_flanger.mix = 0;
            rack.set_fx(fx);
            rack.slicer_steps[0] = StepPattern::from_bits(0x5555);
            rack.slicer_steps[1] = StepPattern::from_bits(0xaaaa);
            rack.sequences = [false; CHANNELS];
            rack.transport.bpm = 120;
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            // 128 frames per cell. All four gates can start alongside Flanger
            // and both slot/assignment messages for every channel on this block.
            for step in 0..18u8 {
                // Both intermediate nodes must be visible before the downstream gate closes.
                let node = if step % 2 == 0 {
                    BeatEffect::Flanger
                } else {
                    BeatEffect::Filter
                };
                rack.inspect_beat = Some((node, Channel::Two));
                rack.render(tracks, &mut buses)?;
                assert_eq!(buses[SCOPE_BUS], buses[Channel::Two.source_bus()]);
                let view = View::BeatFx(BeatEffect::Slicer);
                assert_eq!(
                    Channel::Two.scope_samples(Part::Mono, view, &buses),
                    buses[STRIP_BUS + 1].map(|v| v.inner() >> 3)
                );
                assert_eq!(rack.beat_step(), step & 15);
                for channel in Channel::ALL {
                    let i = channel.index();
                    let dry = &buses[channel.source_bus()][17..];
                    let gated = &buses[STRIP_BUS + i][17..];
                    assert!(dry.iter().any(|s| s.inner() != 0));
                    if rack.slicer_steps[i].active(step) {
                        assert_eq!(gated, dry);
                    } else {
                        assert!(gated.iter().all(|s| s.inner() == 0));
                    }
                }
            }
            rack.transport.toggle();
            rack.render(tracks, &mut buses)?;
            assert_eq!(rack.beat_step(), 0);
            assert_eq!(buses[STRIP_BUS][17..], buses[0][17..]);
            rack.render(tracks, &mut buses)?;
            assert_eq!(rack.beat_step(), 1);
            assert!(buses[STRIP_BUS][17..].iter().all(|s| s.inner() == 0));
            rack.transport.bpm = 60;
            rack.render(tracks, &mut buses)?;
            assert_eq!(rack.beat_step(), 2);
            rack.render(tracks, &mut buses)?;
            assert_eq!(rack.beat_step(), 2);
            rack.transport.toggle();
            rack.skip_frames(256, |_, _, _| {})?;
            rack.render(tracks, &mut buses)?;
            assert_eq!(rack.beat_step(), 4);
            fx.slicers[0].enabled = false;
            rack.set_fx(fx);
            rack.render(tracks, &mut buses)?;
            assert_eq!(buses[STRIP_BUS], buses[0]);
            Ok(())
        })
    }

    #[test]
    fn echo_steps_gate_the_send_at_the_audio_frame_and_restore_it_on_stop() -> Result<(), Error> {
        with_instrument(32_000, |rack| {
            let mut tracks = Track::TEST_TRACKS;
            tracks[0].voice.gate.note = Some(note(69, 100));
            let mut mixer = Mixer::DRY;
            mixer.0[0].delay = 128;
            rack.set_mixer(mixer);
            rack.sequences = [false; CHANNELS];
            rack.beat_steps[0].toggle(1);
            rack.transport.bpm = 120;
            rack.transport.toggle();
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            for block in 0..64 {
                rack.render(tracks, &mut buses)?;
                for i in 0..128 {
                    let signal = buses[STRIP_BUS][i];
                    assert_eq!(
                        buses[DELAY_SEND][i],
                        if (4_000..8_000).contains(&(block * 128 + i)) {
                            I24::default()
                        } else {
                            signal
                        }
                    );
                }
                if block == 40 {
                    assert!(buses[STRIP_BUS].iter().any(|s| s.inner() != 0));
                }
            }
            rack.beat_steps[0].toggle(2);
            rack.render(tracks, &mut buses)?;
            assert_eq!(buses[DELAY_SEND], [I24::default(); 128]);
            rack.transport.toggle();
            rack.render(tracks, &mut buses)?;
            assert_eq!(buses[DELAY_SEND], buses[STRIP_BUS]);
            Ok(())
        })
    }

    #[test]
    fn echo_throw_closes_the_input_and_lets_the_feedback_ring() -> Result<(), Error> {
        use crate::fx::BeatEffect;

        with_instrument(32_000, |rack| {
            let mut tracks = Track::TEST_TRACKS;
            tracks[0].voice.gate.note = Some(note(69, 100));
            let mut mixer = Mixer::DRY;
            mixer.0[0].delay = 128;
            rack.set_mixer(mixer);
            rack.sequences = [false; CHANNELS];
            rack.transport.bpm = 240;
            rack.transport.toggle();
            let mut fx = Fx::INITIAL;
            fx.feedback = 50;
            fx.delay.wet = 128;
            fx.beats = wavegraph_fx::BeatDivision::from_ratio(1, 16).expect("1/16 beat");
            rack.set_fx(fx);

            // 1/16 beat at 240 BPM is exactly 500 frames at 32 kHz.
            let mut buses = [[I24::default(); 500]; BUS_COUNT];
            rack.render(tracks, &mut buses)?;
            let captured = buses[DELAY_SEND].map(|s| s.inner() / 256);
            assert!(captured.iter().any(|&sample| sample != 0));

            fx.edit_beat(Channel::One, BeatEffect::Echo, [0; 4], 0, true);
            rack.set_fx(fx);
            rack.transport.toggle();
            rack.render(tracks, &mut buses)?;
            assert_eq!(buses[DELAY_SEND], [I24::default(); 500]);
            assert!(buses[DRY_BUS].iter().any(|s| s.inner() != 0));
            assert_eq!(
                buses[DELAY_RETURN].map(I24::inner),
                captured.map(|s| s << 8)
            );

            // The shared return includes the previous pass even while the echo input is closed.
            Channel::Four.capture_scope(Part::Tr909, View::BeatFx(BeatEffect::Echo), &mut buses);
            assert_eq!(buses[SCOPE_BUS].map(I24::inner), captured.map(|s| s << 8));

            fx.edit_beat(Channel::One, BeatEffect::Echo, [0; 4], 0, true);
            rack.set_fx(fx);
            rack.render(tracks, &mut buses)?;
            assert_eq!(buses[DELAY_SEND], buses[STRIP_BUS]);
            assert_eq!(
                buses[DELAY_RETURN].map(I24::inner),
                captured.map(|s| (s / 2) << 8)
            );

            // The FREE rack bypass still mutes the return independently of the Beat FX send.
            fx.edit_beat(Channel::One, BeatEffect::Echo, [0; 4], 0, true);
            fx.edit(Device::Delay, [0, 0, 0, -1], true);
            rack.set_fx(fx);
            rack.render(tracks, &mut buses)?;
            assert_eq!(buses[DELAY_SEND], buses[STRIP_BUS]);
            assert_eq!(buses[DELAY_RETURN], [I24::default(); 500]);
            Ok(())
        })
    }

    #[test]
    fn spiral_diffuses_a_captured_echo_with_the_send_closed() -> Result<(), Error> {
        use crate::fx::BeatEffect;

        with_instrument(32_000, |rack| {
            let mut tracks = Track::TEST_TRACKS;
            tracks[0].voice.gate.note = Some(note(69, 100));
            rack.sequences = [false; CHANNELS];
            let mut mixer = Mixer::DRY;
            mixer.0[0].delay = 128;
            rack.set_mixer(mixer);

            // Capture one repeat in ordinary Echo. At 240 BPM a beat lasts
            // 32,000 / 4 frames, so one sixteenth fills a 500-frame block.
            rack.transport.bpm = 240;
            let mut fx = Fx::INITIAL;
            fx.feedback = 50;
            fx.delay.wet = 128;
            fx.beats = wavegraph_fx::BeatDivision::from_ratio(1, 16).expect("1/16 beat");
            rack.set_fx(fx);
            let mut buses = [[I24::default(); 500]; BUS_COUNT];
            rack.render(tracks, &mut buses)?;
            let captured = buses[DELAY_SEND].map(|s| s.inner() / 256);
            assert!(captured.iter().any(|&s| s != 0));

            // Select Spiral from another strip and close the input. The
            // shared PCM16 history must survive, with no dry signal added.
            fx.edit_beat(Channel::Four, BeatEffect::Echo, [0; 4], 1, true);
            rack.set_fx(fx);
            rack.render(tracks, &mut buses)?;
            assert_eq!(buses[DELAY_SEND], [I24::default(); 500]);
            assert_eq!(
                buses[DELAY_RETURN].map(I24::inner),
                captured.map(|s| s << 8)
            );

            // Echo would simply halve the captured signal. Spiral feeds
            // shorter reflections back into the second repeat as well.
            rack.render(tracks, &mut buses)?;
            let tail = buses[DELAY_RETURN].map(I24::inner);
            assert!(tail.iter().any(|&s| s != 0));
            assert_ne!(tail, captured.map(|s| (s / 2) << 8));
            Ok(())
        })
    }

    #[test]
    fn strip_activators_and_solo_gate_live_and_sequenced_audio_and_both_sends() -> Result<(), Error>
    {
        with_instrument(32_000, |rack| {
            let mut tracks = Track::TEST_TRACKS;
            tracks[0].voice.gate.note = Some(note(69, 100));
            rack.sequences = [false, false, false, true];
            let mut mixer = Mixer::DRY;
            mixer.0[0].reverb = 128;
            mixer.0[3].delay = 128;
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            rack.transport.toggle();
            for (enabled, solo) in [
                (true, None),
                (false, None),
                (false, Some(Channel::Four)),
                (true, Some(Channel::One)),
                (true, None),
            ] {
                mixer.0[0].enabled = enabled;
                mixer.0[3].enabled = enabled;
                rack.set_mixer(mixer.with_solo(solo));
                rack.render(tracks, &mut buses)?;
                for (channel, send) in [(Channel::One, REVERB_SEND), (Channel::Four, DELAY_SEND)] {
                    let source = buses[channel.source_bus()];
                    assert!(source.iter().any(|s| s.inner() != 0));
                    assert_eq!(
                        buses[send],
                        if solo.map_or(enabled, |c| c == channel) {
                            source
                        } else {
                            [I24::default(); 128]
                        }
                    );
                }
                if let Some(channel) = solo {
                    let stem = buses[STRIP_BUS..][channel.index()];
                    assert_eq!(
                        buses[DRY_BUS].map(I24::inner),
                        stem.map(|s| s.inner() >> DRY_HEADROOM)
                    );
                } else {
                    assert_eq!(buses[DRY_BUS].iter().any(|s| s.inner() != 0), enabled);
                }
            }
            Ok(())
        })
    }

    #[test]
    fn delay_returns_after_the_drum_fader_goes_down_and_the_graph_changes() -> Result<(), Error> {
        // Five milliseconds at 32 kHz is exactly one test block.
        with_instrument(32_000, |instrument| {
            let mut buses = [[I24::default(); 160]; BUS_COUNT];
            let mut parts = Track::TEST_TRACKS;
            instrument.sequences = [false, false, false, true];
            parts[0].voice.gate.note = Some(note(69, 100));
            let mut mixer = Mixer::DRY;
            mixer.0[0].reverb = 128;
            mixer.0[3].delay = 128;
            let mut fx = Fx::INITIAL;
            fx.dynamics_enabled = false; // Inspect the linear dry/return sum at half gain.
            let page = Device::Delay;
            fx.edit(page, [-74, 7, 64, -1], false);
            assert_eq!((fx.time_ms, fx.feedback, fx.delay.wet), (5, 50, 128));
            assert_eq!(fx.reverb, Fx::INITIAL.reverb);
            instrument.set_mixer(mixer);
            instrument.set_fx(fx);
            instrument.transport.toggle();
            instrument.render(parts, &mut buses)?;
            assert_eq!(
                (buses[REVERB_SEND], buses[DELAY_SEND]),
                (
                    buses[Channel::One.source_bus()],
                    buses[Channel::Four.source_bus()]
                )
            );
            assert_eq!(buses[DELAY_RETURN], [I24::default(); 160]);
            let echo = buses[Channel::Four.source_bus()].map(|s| (s.inner() / 256) << 8);
            assert!(echo.iter().any(|&s| s != 0));

            mixer.0[3].level = 0;
            instrument.set_mixer(mixer);
            instrument.set_half_gain(true)?;
            let master = instrument.render(parts, &mut buses)?.map(I24::inner);
            assert_eq!(buses[DELAY_SEND], [I24::default(); 160]);
            assert_eq!(buses[DELAY_RETURN].map(I24::inner), echo);
            for (i, sample) in master.into_iter().enumerate() {
                assert_eq!(
                    sample,
                    ((buses[DRY_BUS][i].inner() << DRY_HEADROOM)
                        + buses[REVERB_RETURN][i].inner()
                        + echo[i])
                        .clamp(-(1 << 23), (1 << 23) - 1)
                        >> 1
                );
            }
            fx.edit(page, [0; 4], true);
            instrument.set_fx(fx);
            instrument.render(parts, &mut buses)?;
            assert!(buses[DELAY_RETURN].iter().all(|s| s.inner() == 0));
            fx.edit(page, [0; 4], true);
            instrument.set_fx(fx);
            instrument.render(parts, &mut buses)?;
            assert_eq!(
                buses[DELAY_RETURN].map(I24::inner),
                echo.map(|s| (s / 1024) << 8)
            );
            // Both returns are now audible from different tracks.
            for _ in 0..3 {
                instrument.render(parts, &mut buses)?;
            }
            assert!(buses[REVERB_RETURN].iter().any(|s| s.inner() != 0));
            assert!(buses[DELAY_RETURN].iter().any(|s| s.inner() != 0));
            Ok(())
        })
    }

    #[test]
    fn organ_chord_stays_live_while_bass_is_played() -> Result<(), Error> {
        with_instrument(44_100, |instrument| {
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let mut parts = Track::TEST_TRACKS;
            let mut keys = Keyboard::<6>::new();
            keys.nav.focus = Channel::Two;
            for pitch in [60, 64, 67, 71] {
                keys.press(note(pitch, 110));
            }
            parts[1].poly_keys = keys.poly_keys();
            instrument.render(parts, &mut buses)?;
            assert!(
                buses[Channel::Two.source_bus()]
                    .iter()
                    .any(|x| x.inner() != 0)
            );
            assert_eq!(buses[Channel::Three.source_bus()].map(I24::inner), [0; 128]);
            // Fifth key displaces the oldest, and releasing it brings back the oldest.
            keys.press(note(74, 95));
            parts[1].poly_keys = keys.poly_keys();
            instrument.render(parts, &mut buses)?;
            assert_eq!(parts[1].poly_keys[0].note, Some(note(74, 95)));
            keys.release(74);
            parts[1].poly_keys = keys.poly_keys();
            assert_eq!(parts[1].poly_keys[3].note, Some(note(60, 110)));
            instrument.render(parts, &mut buses)?;
            keys.nav.focus = Channel::Three;
            keys.press(note(53, 100));
            parts[2].voice.gate = keys.gates()[Channel::Three.index()];
            instrument.render(parts, &mut buses)?;
            assert!(
                buses[Channel::Two.source_bus()]
                    .iter()
                    .any(|x| x.inner() != 0)
            );
            assert!(
                buses[Channel::Three.source_bus()]
                    .iter()
                    .any(|x| x.inner() != 0)
            );
            for pitch in [60, 64, 67, 71] {
                keys.release(pitch);
            }
            parts[1].poly_keys = keys.poly_keys();
            instrument.render(parts, &mut buses)?;
            assert_eq!(parts[1].poly_keys, [PolyKey::EMPTY; POLYPHONY]);
            Ok(())
        })
    }

    #[test]
    fn bass_legato_retrigger_and_panel_changes() {
        let mut controls = Controls::INITIAL;
        let mut keys = Keyboard::<2>::new();
        keys.nav.focus = Channel::Three;
        let mut bass = Voice::INITIAL;
        let mut old = bass;
        keys.press(note(53, 99));
        bass.gate = keys.gates()[Channel::Three.index()];
        assert_eq!(
            &*controls.events(controls, bass, old),
            &[at(BassMessage::NoteOn {
                note: 41,
                accent: false,
                slide: false,
            })]
        );
        old = bass;
        keys.shift_octave(1);
        keys.press(note(60, 100));
        bass.gate = keys.gates()[Channel::Three.index()];
        assert_eq!(
            &*controls.events(controls, bass, old),
            &[at(BassMessage::NoteOn {
                note: 60,
                accent: true,
                slide: true,
            })]
        );
        old = bass;
        keys.release(60);
        keys.release(53);
        keys.shift_octave(-1);
        keys.press(note(60, 100));
        bass.gate = keys.gates()[Channel::Three.index()];
        bass.turn_waveform(Part::Bass, -1);
        controls.turn_knobs([i8::MAX; 4]);
        assert_eq!(controls.readout(controls.last).1, 2000);
        for knob in [Knob::Tuning, Knob::Attack, Knob::Accent, Knob::Overdrive] {
            controls.turn(knob, i8::MAX);
        }
        assert_eq!(
            &*controls.events(Controls::INITIAL, bass, old),
            &[
                at(BassMessage::CutoffHz(8000.0)),
                at(BassMessage::Resonance(1.0)),
                at(BassMessage::EnvOctaves(6.0)),
                at(BassMessage::DecaySeconds(2.0)),
                at(BassMessage::TuningSemitones(12.0)),
                at(BassMessage::AttackSeconds(0.06)),
                at(BassMessage::Accent(1.0)),
                at(BassMessage::Overdrive(1.0)),
                at(BassMessage::Waveform(wavegraph_303::Waveform::Square)),
                at(BassMessage::NoteOn {
                    note: 48,
                    accent: true,
                    slide: false
                }),
            ]
        );
        assert!(controls.events(controls, bass, bass).is_empty());
    }

    #[test]
    fn identical_assignments_play_independent_midi_notes_and_swap_at_a_block_boundary()
    -> Result<(), Error> {
        with_instrument(44_100, |instrument| {
            let mut tracks = [Track::new(Assignment::new(Part::Bass)); CHANNELS];
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let mut keys = Keys::<1>::new();
            for (i, number) in [41, 47, 53, 59].into_iter().enumerate() {
                let status = u8::try_from(i).expect("four channels") | 0x90;
                let (channel, action) = decode_midi([9, status, number, 106]).expect("note on");
                assert_eq!(channel.index(), i);
                keys.midi(channel, action, &mut tracks[i]);
                keys.snapshot(channel, &mut tracks[i]);
            }
            instrument.render(tracks, &mut buses)?;
            for channel in Channel::ALL {
                let bus = &buses[channel.source_bus()];
                assert!(bus.iter().any(|sample| sample.inner() != 0));
            }
            assert_ne!(
                buses[Channel::One.source_bus()],
                buses[Channel::Two.source_bus()]
            );
            assert_ne!(
                buses[Channel::Two.source_bus()],
                buses[Channel::Three.source_bus()]
            );
            assert_ne!(
                buses[Channel::Three.source_bus()],
                buses[Channel::Four.source_bus()]
            );
            keys.clear(Channel::Two);
            tracks[1] = Track::new(Assignment {
                part: Part::Tr909,
                generation: 1,
            });
            keys.midi(Channel::Two, MidiAction::Off(47), &mut tracks[1]);
            instrument.render(tracks, &mut buses)?;
            assert_eq!(buses[Channel::Two.source_bus()], [I24::default(); 128]);
            assert!(
                buses[Channel::Three.source_bus()]
                    .iter()
                    .any(|sample| sample.inner() != 0)
            );
            keys.midi(Channel::Two, MidiAction::On(note(36, 127)), &mut tracks[1]);
            instrument.render(tracks, &mut buses)?;
            assert!(
                buses[Channel::Two.source_bus()]
                    .iter()
                    .any(|sample| sample.inner() != 0)
            );
            let mut lamps = [[DrumLamp::Off; 6]; CHANNELS];
            lamps[1][Drum::Kick as usize] = DrumLamp::Strike;
            assert_eq!(instrument.drums, lamps);
            Ok(())
        })
    }

    #[test]
    fn drum_env_pages_edit_six_levels_independently_of_shape() -> Result<(), Error> {
        for part in [Part::Tr808, Part::Tr909] {
            let mut track = Track::new(Assignment::new(part));
            let initial = track;
            track.edit_panel(View::Envelope, 1, [-64, 0, 12, 80], false);
            track.edit_panel(View::Envelope, 0, [0, -32, 63, 80], true);
            let levels = [0, 64, 76, 64, 32, 127];
            assert_eq!(track.drum_mix().levels, levels);
            assert_eq!(
                track.events(Some(&initial))?.as_slice(),
                &[at(Message::Drum(DrumMessage::Levels(levels)))]
            );
            track.edit_panel(View::Envelope, 1, [0; 4], false);
            assert_eq!(track.drum_mix().page, DrumPage::Shape);
            assert_eq!(track.drums808, initial.drums808);
            assert_eq!(track.decay909, initial.decay909);
        }
        Ok(())
    }

    #[test]
    fn rebirth_lineup_plays_and_each_drum_sidechain_follows_its_selected_kit() -> Result<(), Error>
    {
        use crate::fx::KeySource;
        with_instrument(44_118, |instrument| {
            let nav = Navigation::INITIAL;
            assert_eq!(
                nav.rack.assignments.map(|a| a.part),
                [Part::Bass, Part::Bass, Part::Tr808, Part::Tr909]
            );
            let mut tracks = Track::rack(nav.rack.assignments);
            assert_eq!(instrument.sequences, [true; 4]);
            tracks[1].inserts = [Insert::Compressor(BassFx::INITIAL), Insert::None];
            tracks[1].voice.gate.note = Some(note(65, 100));
            tracks[2]
                .drum_hits_mut()
                .expect("kit")
                .midi
                .push(Drum::Kick, 96);
            instrument.transport.toggle();
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let mut reference = SidechainDucker::<2>::new(44_118, 32, 176).expect("valid insert");
            let controls = [
                FxMessage::SidechainDepth(BassFx::INITIAL.depth),
                FxMessage::SidechainHz(BassFx::INITIAL.split_hz),
            ]
            .map(|message| Event {
                frame: 0,
                port: 0,
                message,
            });
            for (key, source) in [
                (KeySource::Kick, 7),
                (KeySource::Kick808, 5),
                (KeySource::Kit808, 4),
                (KeySource::Kit, 6),
            ] {
                tracks[1].bass_fx().key = key;
                instrument.render(tracks, &mut buses)?;
                let mut expected = [I24::default(); 128];
                reference.process(&mut ProcessContext {
                    frames: 128,
                    inputs: &[&buses[Channel::Two.source_bus()], &buses[source]],
                    outputs: &mut [&mut expected],
                    events: &controls,
                    emit: &mut Err,
                });
                assert_eq!(buses[STRIP_BUS + Channel::Two.index()], expected);
                assert_ne!(buses[4], buses[6]);
                for c in Channel::ALL {
                    assert!(buses[c.source_bus()].iter().any(|s| s.inner() != 0));
                }
            }
            // Reassign channel four mid-kick. Channel three's tail must survive
            // and the new 808 must start silent until the next programmed hit.
            tracks[3] = Track::factory(
                Channel::Four,
                Assignment {
                    part: Part::Tr808,
                    generation: 1,
                },
            );
            instrument.render(tracks, &mut buses)?;
            assert!(buses[4].iter().any(|s| s.inner() != 0));
            assert!(buses[6].iter().all(|s| s.inner() == 0));
            Ok(())
        })
    }

    #[test]
    fn an_808_in_any_slot_accepts_its_six_panel_pads_and_midi_keys() -> Result<(), Error> {
        for channel in Channel::ALL {
            with_instrument(44_118, |instrument| {
                let mut tracks = Track::TEST_TRACKS;
                let i = channel.index();
                let assignment = Assignment {
                    part: Part::Tr808,
                    generation: 1,
                };
                tracks[i] = Track::factory(channel, assignment);
                let mut keys = Keys::<2>::new();
                let mut piano = Piano::<2>::new();
                let mut buses = [[I24::default(); 128]; BUS_COUNT];
                let mut reference = wavegraph_808::Tr808::new(44_118, 1).expect("audio clock");
                // Panel taps and USB MIDI strikes all precede the first render.
                for pad in [53, 55, 57, 59, 60, 62] {
                    piano.press(channel, assignment, note(pad, 64));
                    piano.release(pad);
                }
                piano.pads[i].apply(&mut tracks[i]);
                for n in [
                    note(38, 31),
                    note(38, 105),
                    note(39, 127),
                    note(56, 83),
                    note(51, 127),
                ] {
                    let packet = [9, 0x90 | channel as u8, n.number, n.velocity];
                    let (dest, action) = decode_midi(packet).expect("USB MIDI note");
                    keys.midi(dest, action, &mut tracks[dest.index()]);
                }
                for (voice, velocity) in [
                    (wavegraph_808::Voice::Kick, 64),
                    (wavegraph_808::Voice::Snare, 64),
                    (wavegraph_808::Voice::ClosedHat, 64),
                    (wavegraph_808::Voice::OpenHat, 64),
                    (wavegraph_808::Voice::Clap, 64),
                    (wavegraph_808::Voice::Cowbell, 64),
                    (wavegraph_808::Voice::Snare, 31),
                    (wavegraph_808::Voice::Snare, 105),
                    (wavegraph_808::Voice::Clap, 127),
                    (wavegraph_808::Voice::Cowbell, 83),
                ] {
                    reference.trigger(voice, velocity);
                }
                for _ in 0..2 {
                    instrument.render(tracks, &mut buses)?;
                    let mut mix = [I24::default(); 128];
                    let mut kick = mix;
                    reference.render_mix_kick(&mut mix, &mut kick);
                    assert_eq!(buses[channel.source_bus()], mix);
                    assert_eq!(buses[channel.source_bus() + 1], kick);
                    for other in Channel::ALL.into_iter().filter(|&other| other != channel) {
                        assert!(buses[other.source_bus()].iter().all(|s| s.inner() == 0));
                    }
                }
                let mut lamps = [DrumLamp::Strike; 6];
                // Both hats struck together produce the short open hat.
                lamps[Drum::ClosedHat as usize] = DrumLamp::Off;
                assert_eq!(instrument.drums[i], lamps);
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn fm_assignment_loads_programs_and_routes_panel_notes_and_edits() -> Result<(), Error> {
        use crate::panel::PageButton;
        use wavegraph_fm::{Patch as FmPatch, Ratio};

        with_instrument(44_100, |instrument| {
            let mut keys = Keyboard::<4>::new();
            keys.nav.press(PageButton::Glo);
            keys.nav.turn(1, 0);
            select_instrument(&mut keys.nav, Part::Fm);
            assert_eq!(keys.nav.part(), Part::Fm);
            let channel = keys.nav.focus;
            let i = channel.index();
            keys.tracks[i] = Track::factory(channel, keys.nav.rack.assignments[i]);
            keys.nav.press(PageButton::Glo);
            let tuning = Tuning::new(44_100, 1).expect("audio clock");
            let mut reference = Fm::new(&tuning);
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let mut check = |tracks, messages: &[FmMessage]| -> Result<(), Error> {
                let events: Vec<_, 4> = messages
                    .iter()
                    .map(|&message| Event {
                        frame: 0,
                        port: 0,
                        message,
                    })
                    .collect();
                let mut dry = [I24::default(); 128];
                reference.process(&mut ProcessContext {
                    frames: dry.len(),
                    inputs: &[],
                    outputs: &mut [&mut dry],
                    events: &events,
                    emit: &mut Err,
                });
                instrument.render(tracks, &mut buses)?;
                assert_eq!(buses[channel.source_bus()], dry);
                assert!(dry.iter().any(|s| s.inner() != 0));
                assert!(
                    buses[Channel::Two.source_bus()]
                        .iter()
                        .all(|s| s.inner() == 0)
                );
                Ok(())
            };
            assert_eq!(keys.tracks[i].fm.program, 3);
            assert_eq!(keys.tracks[i].fm.patch, FmPatch::MARIMBA);
            keys.press(note(64, 72));
            keys.press(note(71, 110));
            check(
                keys.tracks,
                &[
                    FmMessage::Patch(FmPatch::MARIMBA),
                    FmMessage::NoteOn {
                        note: 88,
                        velocity: 72,
                    },
                    FmMessage::NoteOn {
                        note: 95,
                        velocity: 110,
                    },
                ],
            )?;
            keys.tracks[i].turn_algorithm(keys.nav.view, None, 2);
            assert_eq!(keys.tracks[i].fm.patch, FmPatch::BELL);
            keys.tracks[i].turn_knobs([1, -3, 1, 2]);
            assert_eq!(
                keys.tracks[i].fm.patch,
                FmPatch {
                    ratio: Ratio::Two,
                    index: 103,
                    modulator: wavegraph_fm::Shape {
                        decay: wavegraph_fm::Time::from_us(2_000_000),
                        ..FmPatch::BELL.modulator
                    },
                    feedback: 8,
                    ..FmPatch::BELL
                }
            );
            keys.nav.press(PageButton::Env);
            assert_eq!(keys.nav.view, View::Envelope);
            keys.tracks[i].edit_panel(keys.nav.view, 0, [1, 0, 0, -1], false);
            assert_eq!(keys.tracks[i].fm.patch.carrier.attack.micros(), 3000);
            keys.tracks[i].edit_panel(keys.nav.view, 1, [0, -1, 0, 0], false);
            assert_eq!(
                keys.tracks[i].fm.patch.modulator.decay,
                FmPatch::BELL.modulator.decay
            );
            keys.tracks[i].edit_panel(keys.nav.view, 0, [0; 4], true);
            keys.tracks[i].turn_algorithm(keys.nav.view, None, -12);
            assert_eq!(keys.tracks[i].fm.patch.pitch_cents, -120);
            assert_eq!(keys.tracks[i].fm.program, 1);
            assert_eq!(
                keys.tracks[i]
                    .fm
                    .envelope(keys.tracks[i].envelope_target)
                    .adsr(),
                FmPatch::BELL.pitch.adsr()
            );
            check(keys.tracks, &[FmMessage::Patch(keys.tracks[i].fm.patch)])?;
            keys.release(64);
            keys.release(71);
            check(
                keys.tracks,
                &[FmMessage::NoteOff(88), FmMessage::NoteOff(95)],
            )?;

            // Wrap from Marimba to Tine EP. The same physical key now
            // starts a new voice in the regular keyboard register.
            keys.nav.press(PageButton::Home);
            keys.tracks[i].turn_algorithm(keys.nav.view, None, -2);
            assert_eq!(keys.tracks[i].fm.patch, FmPatch::MARIMBA);
            keys.tracks[i].turn_algorithm(keys.nav.view, None, 1);
            assert_eq!(keys.tracks[i].fm.program, 0);
            assert_eq!(keys.tracks[i].fm.patch, FmPatch::TINE);
            keys.press(note(64, 64));
            check(
                keys.tracks,
                &[
                    FmMessage::Patch(FmPatch::TINE),
                    FmMessage::NoteOn {
                        note: 64,
                        velocity: 64,
                    },
                ],
            )?;
            Ok(())
        })
    }

    #[test]
    fn marimba_plays_in_the_upper_register_on_the_assignment_scan() {
        let channel = Channel::One;
        let fm = Assignment::new(Part::Fm);
        let mut piano = Piano::<1>::new();
        // The scanner can still have the sampler's slice map when EDIT
        // commits a swap. This black key is outside the sampler pads.
        let played = piano.keyboard_note(channel, fm, note(54, 90), KeyMap::Slices, false);
        assert_eq!(played, Some(note(78, 90)));
        piano.release(54);
        assert!(piano.held.is_empty());
    }

    #[test]
    fn marimba_register_follows_panel_octaves_and_edits_but_leaves_midi_at_pitch() {
        use crate::sequencer::{Sequencer, edit};

        let channel = Channel::One;
        let assignment = Assignment::new(Part::Fm);
        let mut track = Track::factory(channel, assignment);
        track.turn_knobs([0, 1, 0, 0]);
        let map = KeyMap::for_track(&track);
        let mut piano = Piano::<4>::new();
        for (physical, sounding) in [(53, 77), (60, 84), (64, 88), (79, 103)] {
            let played = piano.keyboard_note(channel, assignment, note(physical, 93), map, false);
            assert_eq!(played, Some(note(sounding, 93)));
        }
        assert_eq!(piano.held.len(), 4);

        let mut seq = Sequencer::INITIAL;
        seq.channel = channel;
        seq.record();
        let at = seq.edit_address(Part::Fm, false, None).expect("FM step");
        let edits = edit::Edits::new();
        let played = piano
            .keyboard_note(channel, assignment, note(60, 93), map, false)
            .expect("C4 key");
        assert!(edits.write(at, played, false));
        let step = edits.step(at);
        assert!(edit::events(&step, 0).any(|msg| msg == MidiAction::On(note(84, 93))));
        assert!(edit::events(&step, 6).any(|msg| msg == MidiAction::Off(84)));

        piano.shift_octave(-2);
        assert_eq!(
            piano.keyboard_note(channel, assignment, note(60, 93), map, true),
            Some(note(60, 93))
        );
        assert_eq!(piano.held.len(), 4);

        let mut keys = Keys::<4>::new();
        keys.midi(channel, MidiAction::On(note(60, 93)), &mut track);
        keys.snapshot(channel, &mut track);
        assert_eq!(track.poly_keys[0].note, Some(note(60, 93)));
    }

    #[test]
    fn supersaw_swaps_into_every_strip_with_independent_notes_and_controls() -> Result<(), Error> {
        use crate::panel::{PageButton, View};
        with_instrument(44_118, |instrument| {
            let mut nav = Navigation::INITIAL;
            let mut tracks = Track::rack(nav.rack.assignments);
            let mut keys = Keys::<2>::new();
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            instrument.render(tracks, &mut buses)?;
            nav.press(PageButton::Glo);
            let tuning = Tuning::new(44_118, 1).expect("audio clock");
            let mut voices = core::array::from_fn::<_, CHANNELS, _>(|_| Supersaw::new(&tuning));
            for channel in Channel::ALL {
                let i = channel.index();
                nav.turn(1, 0);
                assert_eq!((nav.view, nav.focus), (View::Channel, channel));
                select_instrument(&mut nav, Part::Supersaw);
                assert_eq!(nav.part(), Part::Supersaw);
                tracks[i] = Track::factory(channel, nav.rack.assignments[i]);
                assert!(tracks[i].voice_tap);
                let knobs = [[-12, 50, 8, -20], [127; 4], [-128; 4], [6, 20, -32, 16]][i];
                tracks[i].turn_knobs(knobs);
                assert_eq!(
                    (
                        tracks[i].voice.cutoff_hz(),
                        tracks[i].saw.resonance,
                        tracks[i].saw.detune,
                        tracks[i].saw.mix
                    ),
                    [
                        (1250, 50, 88, 76),
                        (20000, 127, 127, 127),
                        (10, 0, 0, 0),
                        (10000, 20, 48, 112)
                    ][i]
                );
                tracks[i].edit_panel(View::Envelope, 0, [1, 2, -8, 4], false);
                tracks[i].edit_panel(View::Envelope, 1, [2, -2, 8, 1], false);
                let number = [55, 62, 69, 76][i];
                let (dest, on) =
                    decode_midi([9, 0x90 | channel as u8, number, 109]).expect("MIDI note");
                keys.midi(dest, on, &mut tracks[i]);
                keys.snapshot(dest, &mut tracks[i]);
                let spec = [
                    SawMessage::CutoffHz(tracks[i].voice.cutoff_hz()),
                    SawMessage::Resonance(tracks[i].saw.resonance),
                    SawMessage::Detune(tracks[i].saw.detune),
                    SawMessage::Mix(tracks[i].saw.mix),
                    SawMessage::AmpEnvelope(tracks[i].voice_envelope.adsr()),
                    SawMessage::FilterEnvelope(tracks[i].saw.filter_envelope.adsr()),
                    SawMessage::NoteOn {
                        note: number,
                        velocity: 109,
                    },
                ]
                .map(|message| Event {
                    frame: 0,
                    port: 0,
                    message,
                });
                voices[i].process(&mut ProcessContext::<_, I24> {
                    frames: 0,
                    inputs: &[],
                    outputs: &mut [&mut []],
                    events: &spec,
                    emit: &mut Err,
                });
            }
            nav.press(PageButton::Glo);
            nav.press(PageButton::Env);
            assert_eq!(nav.view, View::Envelope);
            for block in 0..3 {
                if block == 1 {
                    // Swapping away during a held note discards only this engine.
                    nav.press(PageButton::Glo);
                    nav.turn(1, 0);
                    select_instrument(&mut nav, Part::Mono);
                    assert_eq!(nav.part(), Part::Mono);
                    keys.clear(Channel::Four);
                    tracks[3] = Track::factory(Channel::Four, nav.rack.assignments[3]);
                }
                instrument.render(tracks, &mut buses)?;
                for (i, reference) in voices.iter_mut().enumerate() {
                    let channel = Channel::ALL[i];
                    let source = &buses[channel.source_bus()];
                    if i == 3 && block != 0 {
                        assert!(source.iter().all(|s| s.inner() == 0));
                        continue;
                    }
                    let mut expected = [I24::default(); 128];
                    reference.process(&mut ProcessContext {
                        frames: 128,
                        inputs: &[],
                        outputs: &mut [&mut expected],
                        events: &[],
                        emit: &mut Err,
                    });
                    assert_eq!(*source, expected);
                    assert!(source.iter().any(|s| s.inner() != 0));
                    assert!(
                        buses[channel.source_bus() + 1]
                            .iter()
                            .all(|s| s.inner() == 0)
                    );
                    assert_eq!(
                        channel.scope_samples(Part::Supersaw, View::Scope, &buses),
                        expected.map(|s| (s.inner() * 3) >> 3)
                    );
                }
            }
            Ok(())
        })
    }

    #[test]
    fn supersaw_select_edits_only_the_visible_envelope() -> Result<(), Error> {
        let mut nav = Navigation::INITIAL;
        nav.rack.assignments[0] = Assignment::new(Part::Supersaw);
        let mut track = Track::new(nav.rack.assignments[0]);
        let initial = track;
        nav.press(crate::panel::PageButton::Env);
        assert_eq!(nav.view, View::Envelope);
        track.edit_panel(nav.view, -1, [1, 2, 3, 4], false);
        assert_eq!(track.envelope_target, EnvelopeTarget::Modulation);
        assert_eq!(track.voice_envelope, initial.voice_envelope);
        assert_eq!(track.voice, initial.voice);
        assert_eq!(
            track.events(Some(&initial))?.as_slice(),
            &[at(SawMessage::FilterEnvelope(
                track.saw.filter_envelope.adsr()
            ))]
        );
        let filter = track;
        track.edit_panel(nav.view, 0, [2, 3, -4, 5], true);
        assert_eq!(track.envelope_target, EnvelopeTarget::Amp);
        assert_eq!(track.saw.filter_envelope, filter.saw.filter_envelope);
        assert_eq!(track.voice_tap, initial.voice_tap);
        assert_eq!(
            track.events(Some(&filter))?.as_slice(),
            &[at(SawMessage::AmpEnvelope(track.voice_envelope.adsr()))]
        );
        let amp = track;
        track.edit_panel(nav.view, 1, [0; 4], false);
        assert!(track.events(Some(&amp))?.is_empty());
        assert_eq!(track.saw.filter_envelope, filter.saw.filter_envelope);
        nav.press(crate::panel::PageButton::Env);
        track.edit_panel(nav.view, -1, [0; 4], true);
        assert_eq!(
            (nav.view, track.voice.transpose, track.voice_tap),
            (View::Scope, -1, false)
        );
        Ok(())
    }

    #[test]
    fn select_reaches_two_octaves_down_only_on_the_organs() {
        let mut track = Track::factory(Channel::One, Assignment::new(Part::Wavetable));
        for (bank, initial, low) in [(0, -24, -24), (1, -24, -24), (2, 0, -12), (3, 0, -12)] {
            assert_eq!(track.voice.waveform, bank);
            track.turn_select(0);
            assert_eq!(track.voice.transpose, initial);
            track.turn_select(i8::MIN);
            assert_eq!(track.voice.transpose, low);
            track.turn_select(1);
            assert_eq!(track.voice.transpose, low + 1);
            track.turn_select(i8::MAX);
            assert_eq!(track.voice.transpose, 12);
            track.turn_select(initial - 12);
            track.turn_algorithm(View::Scope, None, 1);
        }
    }

    #[test]
    fn wavetable_recalls_the_organ_keyboard_and_attack_after_a_waveedit_program() {
        let mut track = Track::factory(Channel::One, Assignment::new(Part::Wavetable));
        let initial = track.wave_program().scan;
        assert_eq!(initial, WAVE_PRESETS[0].scan);
        track.turn_knobs([0, 0, -2, 0]);
        assert_eq!(track.wave_program().scan.travel_ms, 50);
        track.turn_knobs([0, 0, 2, 0]);
        assert_eq!(track.wave_program().scan, initial);
        track.turn_select(5);
        track.turn_knobs([2, 0, 0, 0]);
        let edited = track;
        track.turn_algorithm(View::Scope, None, 1);
        assert_eq!(track.wave_program().scan, initial);
        assert!(track.uses_house_patterns());
        track.turn_algorithm(View::Scope, None, 1);
        assert_eq!(track.wave_program().scan, Scan::RESONANT);
        assert_eq!(track.polyphony.mode, VoiceMode::Poly);
        assert_eq!(track.voice.transpose, 0);
        assert_eq!(track.voice_envelope.adsr(), WAVE_PRESETS[2].envelope);
        assert!(!track.uses_house_patterns());
        track.turn_algorithm(View::Scope, None, -2);
        assert_eq!(track.wave_program(), edited.wave_program());
        assert_eq!(track.polyphony, edited.polyphony);
        assert_eq!(track.voice.transpose, -19);
        assert_eq!(track.voice_envelope, edited.voice_envelope);
        assert!(track.uses_house_patterns());
    }

    #[test]
    fn wavetable_edit_wheel_follows_an_encoder_at_its_end_stop() -> Result<(), Error> {
        let mut track = Track::new(Assignment::new(Part::Wavetable));
        track.turn_algorithm(View::Scope, None, 2);
        let initial = track;
        assert_eq!(track.wave_program().scan.end, 127);
        track.edit_panel(View::Scope, 0, [0, 1, 0, 0], false);
        assert_eq!(track.wave_program().cursor, 1);
        assert!(track.events(Some(&initial))?.is_empty());
        track.edit_panel(View::Scope, 0, [0; 4], false);
        assert_eq!(track.wave_program().cursor, 1);
        Ok(())
    }

    #[test]
    fn wavetable_position_edits_follow_the_selected_program_and_leave_amp_independent()
    -> Result<(), Error> {
        let mut track = Track::new(Assignment::new(Part::Wavetable));
        track.turn_algorithm(View::Scope, None, 2);
        let initial = track;
        // One click left from STEP wraps to ENV. Knob 3 now edits its attack.
        track.edit_panel(View::Scope, 0, [0, 0, 1, -1], false);
        let quick = track.wave_program();
        assert_eq!(quick.scan.mode, wavegraph_wavetable::Mode::Envelope);
        assert_eq!(quick.scan.travel_ms, Scan::RESONANT.travel_ms);
        assert_eq!(quick.position_envelope.adsr().attack_us, 100_000);
        track.edit_panel(View::Envelope, -1, [0, 2, -4, 1], false);
        let resonant = track.wave_program();
        assert_ne!(quick.position_envelope, resonant.position_envelope);
        assert_eq!(track.voice_envelope, initial.voice_envelope);
        assert_eq!(track.voice_tap, initial.voice_tap);
        assert_eq!(track.voice.transpose, initial.voice.transpose);
        assert_eq!(
            track.events(Some(&initial))?.as_slice(),
            &[
                at(WaveMessage::Scan(resonant.scan)),
                at(WaveMessage::PositionEnvelope(
                    resonant.position_envelope.adsr()
                )),
            ]
        );
        let before = track;
        track.turn_algorithm(View::Scope, None, 1);
        assert_eq!(track.wave_program(), WaveProgram::new(Scan::VOCAL));
        assert!(
            track
                .events(Some(&before))?
                .contains(&at(WaveMessage::PositionEnvelope(
                    EnvelopeControls::WAVETABLE_POSITION.adsr()
                )))
        );
        track.turn_algorithm(View::Scope, None, -1);
        assert_eq!(track.wave_program(), resonant);
        let before = track;
        track.edit_panel(View::Envelope, 0, [2, 0, 0, 0], true);
        assert_eq!(
            track.events(Some(&before))?.as_slice(),
            &[at(WaveMessage::Envelope(track.voice_envelope.adsr()))]
        );
        assert_eq!(track.wave_program(), resonant);
        Ok(())
    }

    #[test]
    fn each_strip_can_play_a_wavetable_chord_and_recall_its_waveedit_programs() -> Result<(), Error>
    {
        use crate::panel::PageButton;
        use wavegraph_wavetable::{Mode, Scan};
        with_instrument(44_100, |instrument| {
            let mut nav = Navigation::INITIAL;
            let mut tracks = Track::rack(nav.rack.assignments);
            let mut keys = Keys::<2>::new();
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            nav.press(PageButton::Glo);
            for channel in Channel::ALL {
                let i = channel.index();
                nav.turn(1, 0);
                select_instrument(&mut nav, Part::Wavetable);
                assert_eq!((nav.focus, nav.part()), (channel, Part::Wavetable));
                let track = &mut tracks[i];
                *track = Track::factory(channel, nav.rack.assignments[i]);
                track.turn_algorithm(View::Scope, None, 2);
                track.turn_knobs([5, -10, -2, 1]);
                assert_eq!(
                    track.wave_program().scan,
                    Scan {
                        start: 41,
                        end: 117,
                        travel_ms: 1100,
                        mode: Mode::Smooth,
                    }
                );
                track.turn_algorithm(View::Scope, None, 1);
                assert_eq!(track.wave_program().scan, Scan::VOCAL);
                track.turn_knobs([0, 0, -127, 0]); // One traversal in 50 ms.
                for key in [57, 60, 64] {
                    keys.midi(channel, MidiAction::On(note(key, 108)), track);
                }
                keys.snapshot(channel, track);
                instrument.render(tracks, &mut buses)?;
                let events = &instrument.events[i];
                for number in [57, 60, 64] {
                    assert!(events.contains(&at(WaveMessage::NoteOn {
                        note: number,
                        velocity: 108
                    })));
                }
                assert!(buses[channel.source_bus()].iter().any(|v| v.inner() != 0));
                assert!(
                    buses[channel.source_bus() + 1]
                        .iter()
                        .all(|v| v.inner() == 0)
                );
            }
            assert!(
                instrument
                    .wave_frames
                    .windows(2)
                    .all(|pair| pair[0] > pair[1])
            );
            tracks[0].turn_algorithm(View::Scope, None, -1);
            keys.midi(Channel::One, MidiAction::Off(60), &mut tracks[0]);
            keys.snapshot(Channel::One, &mut tracks[0]);
            instrument.render(tracks, &mut buses)?;
            assert!(instrument.events[0].contains(&at(WaveMessage::NoteOff(60))));
            assert!(
                instrument.events[0]
                    .contains(&at(WaveMessage::Scan(tracks[0].wave_program().scan)))
            );
            assert_eq!(instrument.wave_frames[0] >> 8, 20);
            assert!(
                instrument.events[1..]
                    .iter()
                    .all(|events| events.is_empty())
            );
            tracks[0] = Track::factory(Channel::One, Assignment::new(Part::Supersaw));
            instrument.render(tracks, &mut buses)?;
            assert!(buses[0].iter().all(|v| v.inner() == 0));
            assert!(
                buses[Channel::Two.source_bus()]
                    .iter()
                    .any(|v| v.inner() != 0)
            );
            Ok(())
        })
    }

    #[test]
    fn live_supersaw_key_takes_over_its_playing_lane_and_releases_after_stop() -> Result<(), Error>
    {
        with_instrument(44_118, |instrument| {
            let mut nav = Navigation::INITIAL;
            nav.rack.assignments[0] = Assignment::new(Part::Supersaw);
            let mut tracks = Track::rack(nav.rack.assignments);
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let mut keys = Keys::<1>::new();
            let mut piano = Piano::<1>::new();
            instrument.transport.toggle();
            instrument.render(tracks, &mut buses)?;
            assert!(instrument.events[0].contains(&at(SawMessage::NoteOn {
                note: 69,
                velocity: 100
            })));
            let note = note(69, 123); // Same pitch as the first sequenced note.
            piano.press(nav.focus, nav.rack.assignments[0], note);
            keys.panel(&[], &piano.held, &tracks);
            keys.snapshot(nav.focus, &mut tracks[0]);
            instrument.render(tracks, &mut buses)?;
            assert_eq!(
                instrument.events[0].as_slice(),
                &[
                    at(SawMessage::NoteOff(69)),
                    at(SawMessage::NoteOn {
                        note: 69,
                        velocity: 123
                    })
                ]
            );
            instrument.transport.toggle();
            instrument.render(tracks, &mut buses)?;
            assert!(buses[0].iter().any(|s| s.inner() != 0));
            let before = piano.held.clone();
            piano.release(note.number);
            keys.panel(&before, &piano.held, &tracks);
            keys.snapshot(nav.focus, &mut tracks[0]);
            instrument.render(tracks, &mut buses)?;
            assert!(instrument.events[0].contains(&at(SawMessage::NoteOff(69))));
            instrument.render(tracks, &mut buses)?;
            assert!(buses[0].iter().all(|s| s.inner() == 0));
            Ok(())
        })
    }

    #[test]
    fn overlapping_303_assignments_take_over_and_reassign_independently() -> Result<(), Error> {
        with_instrument(44_100, |instrument| {
            let mut tracks = Track::rack(Navigation::SYNTH_RACK.rack.assignments);
            tracks[0] = Track::factory(Channel::One, Assignment::new(Part::Bass));
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            instrument.sequences = [true, false, true, false];
            instrument.transport.toggle();
            instrument.render(tracks, &mut buses)?;
            assert_eq!(
                buses[Channel::One.source_bus()],
                buses[Channel::Three.source_bus()]
            );
            assert_eq!(
                Channel::ALL.map(|c| instrument.bass_automation(c).is_some()),
                [true, false, true, false]
            );

            tracks[0].voice.gate.note = Some(note(55, 110));
            instrument.render(tracks, &mut buses)?;
            assert_eq!(
                Channel::ALL.map(|c| instrument.bass_automation(c).is_some()),
                [false, false, true, false]
            );
            assert_ne!(
                buses[Channel::One.source_bus()],
                buses[Channel::Three.source_bus()]
            );

            tracks[0] = Track::factory(
                Channel::One,
                Assignment {
                    part: Part::Tr909,
                    generation: 1,
                },
            );
            tracks[0]
                .drum_hits_mut()
                .expect("kit")
                .midi
                .push(Drum::Clap, 127);
            let previous_phase = instrument.position;
            instrument.render(tracks, &mut buses)?;
            assert_ne!(instrument.position, previous_phase);
            assert_eq!(instrument.drums[0][Drum::Clap as usize], DrumLamp::Strike);
            assert!(
                buses[Channel::One.source_bus()]
                    .iter()
                    .any(|sample| sample.inner() != 0)
            );
            assert!(
                buses[Channel::Three.source_bus()]
                    .iter()
                    .any(|sample| sample.inner() != 0)
            );
            assert!(instrument.bass_automation(Channel::Three).is_some());
            Ok(())
        })
    }

    #[test]
    fn panel_and_usb_controls_share_a_channel_with_independent_pattern_selection()
    -> Result<(), Error> {
        with_instrument(44_118, |instrument| {
            let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
            let mut piano = Piano::<2>::new();
            let mut keys = Keys::<2>::new();
            piano.event(
                Channel::One,
                tracks[0].assignment,
                MidiAction::On(note(53, 99)),
            );
            keys.panel(&[], &piano.held, &tracks);
            keys.snapshot(Channel::One, &mut tracks[0]);
            assert_eq!(tracks[0].voice.gate.note, Some(note(41, 99)));
            let before = piano.held.clone();
            piano.event(Channel::Two, tracks[1].assignment, MidiAction::Off(53));
            keys.panel(&before, &piano.held, &tracks);
            keys.snapshot(Channel::One, &mut tracks[0]);
            assert!(tracks[0].voice.gate.note.is_none());
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            instrument.select_patterns([
                Slot::KEYS[3].1,
                Slot::FIRST,
                Slot::KEYS[1].1,
                Slot::FIRST,
            ]);
            instrument.render(tracks, &mut buses)?;
            assert_eq!(instrument.banks().map(|p| p.slot.number()), [4, 1, 2, 1]);
            let original = tracks[0];
            for cc in crate::bass::voice_ccs() {
                let (c, m) = decode_midi([11, 0xb1, cc, 93]).expect("channel two CC");
                keys.midi(c, m, &mut tracks[c.index()]);
            }
            instrument.render(tracks, &mut buses)?;
            for cc in crate::bass::voice_ccs() {
                let parameter = crate::bass::midi_parameter(cc, 93).expect("panel-mapped CC");
                assert!(
                    instrument.events[1].contains(&at(parameter)) || cc == crate::bass::CC_WAVE
                );
            }
            assert!(tracks[0] == original);
            Ok(())
        })
    }

    #[test]
    fn usb_reconnect_during_midi_drain_keeps_the_first_new_note() {
        use crate::keys::MidiEvent;
        use core::cell::Cell;

        let mut keyboard = Keyboard::<1>::new();
        let panel_note = note(48, 80);
        let usb_note = note(60, 100);
        keyboard.press(panel_note);
        let generation = keyboard.tracks[0].assignment.generation;
        let midi = |epoch, action: MidiAction| MidiEvent {
            epoch,
            generation,
            channel: Channel::One,
            action: action.into(),
        };
        let epoch = Cell::new(1);
        let queued = [
            (1, midi(1, MidiAction::Control(1, 17))),
            (2, midi(1, MidiAction::Control(1, 99))),
            (2, midi(2, MidiAction::On(usb_note))),
        ];
        let events = queued.into_iter().map(|(session_at_dequeue, event)| {
            epoch.set(session_at_dequeue);
            event
        });
        keyboard
            .keys
            .drain_midi(&mut keyboard.tracks, events, || epoch.get());
        keyboard.snapshot();
        assert_eq!(keyboard.tracks[0].voice.gate.note, Some(usb_note));
        assert_eq!(keyboard.tracks[0].lfo.depth, 17);

        keyboard.keys.midi(
            Channel::Three,
            MidiAction::Control(crate::bass::CC_SLIDE, 127),
            &mut keyboard.tracks[2],
        );
        assert!(keyboard.tracks[2].bass.slide);
        epoch.set(3);
        keyboard
            .keys
            .drain_midi(&mut keyboard.tracks, core::iter::empty(), || epoch.get());
        keyboard.snapshot();
        assert_eq!(keyboard.tracks[0].voice.gate.note, Some(panel_note));
        assert!(!keyboard.tracks[2].bass.slide);
    }

    #[test]
    fn midi_note_off_and_disconnect_leave_the_panel_notes_alone() {
        let mut keys = Keyboard::<2>::new();
        keys.press(note(60, 80));
        for (packet, expected) in [
            ([9, 0x90, 60, 100], Some(note(60, 100))),
            ([9, 0x90, 67, 100], Some(note(67, 100))),
            ([9, 0x90, 67, 0], Some(note(60, 100))),
        ] {
            let (channel, action) = decode_midi(packet).expect("channel one message");
            keys.keys.midi(channel, action, &mut keys.tracks[0]);
            keys.snapshot();
            assert_eq!(keys.tracks[0].voice.gate.note, expected);
        }
        keys.keys
            .drain_midi(&mut keys.tracks, core::iter::empty(), || 1);
        keys.snapshot();
        assert_eq!(keys.tracks[0].voice.gate.note, Some(note(60, 80)));
        assert!(decode_midi([9, 0x94, 60, 100]).is_none());
    }
}

#[cfg(test)]
mod hoover_tests {
    use super::*;

    #[test]
    fn envelope_knobs_reach_the_displayed_limits_on_each_page() {
        let mut track = Track::new(Assignment::new(Part::Hoover));
        for (page, select, limits) in [
            (HooverPage::Times, 0, [127; 4]),
            (HooverPage::Levels, 1, [127; 4]),
            (HooverPage::Dco, 1, [3, 5, 5, 3]),
            (HooverPage::Tone, 1, [3, 127, 127, 3]),
        ] {
            track.edit_panel(View::Envelope, select, [i8::MAX; 4], false);
            let knobs = page
                .knobs(&mut track.hoover_patch())
                .map(|(value, max)| (*value, max));
            assert_eq!(knobs, limits.map(|max| (max, max)));
            track.edit_panel(View::Envelope, 0, [i8::MIN; 4], false);
            assert_eq!(
                page.knobs(&mut track.hoover_patch())
                    .map(|(value, _)| *value),
                [0; 4]
            );
        }
    }

    #[test]
    fn editor_exposes_three_independent_levels_and_oscillator_programming() {
        let mut track = Track::new(Assignment::new(Part::Hoover));
        assert_eq!(track.hoover_patch(), HooverPatch::DOMINATOR);
        track.edit_panel(View::Envelope, 1, [20, -80, -30, 45], false);
        assert_eq!(track.hoover_patch().levels, [44, 47, 57]);
        assert_eq!(track.hoover_patch().resonance, 45);
        track.edit_panel(View::Envelope, 1, [-3, -2, -2, -1], false);
        let patch = track.hoover_patch();
        assert_eq!(
            [
                patch.pulse_wave,
                patch.saw_wave,
                patch.sub_wave,
                patch.sub_level
            ],
            [0, 1, 3, 2]
        );
        track.edit_panel(View::Envelope, 1, [2, -10, -127, 2], false);
        let patch = track.hoover_patch();
        assert_eq!(
            [patch.hpf, patch.filter_env, patch.pwm_rate, patch.noise],
            [2, 65, 0, 3]
        );
        track.turn_algorithm(View::Scope, None, 1);
        assert_eq!(track.hoover_patch(), HooverPatch::HOOVER);
        track.turn_algorithm(View::Scope, None, 1);
        assert_eq!(track.hoover_patch().times, [99, 78, 75, 92]);
        assert_eq!(track.hoover_patch().levels, [68, 127, 127]);
    }
}
