#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

#[cfg(feature = "catalog")]
mod catalog;
#[cfg(feature = "catalog")]
pub use catalog::INSTRUMENT;
#[cfg(feature = "compact")]
mod excitation;
pub mod parameter;
#[cfg(feature = "ui")]
mod ui;
mod voice;

pub use parameter::DESCRIPTORS;
use wavegraph_core::sample::FromSample;
use wavegraph_core::{Port, Preset, PresetBank, Process, ProcessContext};
use wavegraph_voices::{VoiceBank, VoiceState};

/// One independently pitched string bank per simultaneous note.
pub const POLYPHONY: usize = 4;

/// Initial spectrum, decay, and body response of each pluck.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
    /// Metallic upper partials and a delayed swell in the fundamental.
    Glass,
    /// A shorter, rounder pluck with a pronounced upper-register attack.
    Nylon,
    /// Fingered fretless bass with a sustained root and swelling overtones.
    Bass,
}

/// A single automatic wheel gesture, timed relative to each pick.
///
/// All durations are in milliseconds. Wait for `delay_ms`, rise to
/// `depth` semitones, stay there for `hold_ms`, then return to pitch.
/// Negative depth bends down. The manual wheel remains live throughout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bend {
    /// Signed excursion in semitones, -12 to 12. Zero disables the gesture.
    pub depth: i8,
    /// Time before the string starts bending, 0 to 1000 ms.
    pub delay_ms: u16,
    /// Time to reach full excursion, 1 to 1000 ms.
    pub rise_ms: u16,
    /// Time at full excursion, 0 to 1000 ms.
    pub hold_ms: u16,
    /// Time to return home, 1 to 1000 ms.
    pub return_ms: u16,
}

/// Editable settings. Each note retains its own copy through release.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Params {
    /// String and body response.
    pub tone: Tone,
    /// Per-note pitch contour.
    pub bend: Bend,
}

impl Params {
    /// Glass pluck. The player sets the interval with a slide or the wheel.
    pub const NINE_PM: Self = Self {
        tone: Tone::Glass,
        bend: Bend {
            depth: 0,
            delay_ms: 262,
            rise_ms: 110,
            hold_ms: 131,
            return_ms: 100,
        },
    };
    /// A softer keyboard sound for live wheel moves.
    pub const NYLON: Self = Self {
        tone: Tone::Nylon,
        ..Self::NINE_PM
    };
    /// HOOKY fretless bass at concert pitch. Use overlapping keys for slides.
    pub const BASS: Self = Self {
        tone: Tone::Bass,
        ..Self::NINE_PM
    };
}

impl Default for Params {
    fn default() -> Self {
        Self::NINE_PM
    }
}

/// A named, recallable guitar sound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FactoryPreset {
    name: &'static str,
    description: &'static str,
    /// Initial controls before live edits.
    pub params: Params,
}

impl Preset for FactoryPreset {
    fn name(&self) -> &'static str {
        self.name
    }
    fn description(&self) -> &'static str {
        self.description
    }
}

/// Program order shared with the rack. The first program is index zero.
pub const PRESETS: &[FactoryPreset] = &[
    FactoryPreset {
        name: "9PM",
        description: "Glass pluck with finger slides and manual wheel control.",
        params: Params::NINE_PM,
    },
    FactoryPreset {
        name: "NYLON",
        description: "Softer, faster-decaying pluck with manual wheel control.",
        params: Params::NYLON,
    },
    FactoryPreset {
        name: "HOOKY",
        description: "Fretless bass with a round attack and singing sustain.",
        params: Params::BASS,
    },
];

impl<const N: usize, const R: usize, const B: usize, const H: usize> PresetBank
    for GuitarVoices<N, R, B, H>
{
    type Preset = FactoryPreset;
    fn presets(&self) -> &[FactoryPreset] {
        PRESETS
    }
    fn load_preset(&mut self, preset: FactoryPreset) {
        self.apply(Message::Program(preset.params));
    }
}

/// Frame-timed commands for the message inlet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    /// Pick a new string or restrike the same key.
    NoteOn {
        /// MIDI key number (0 to 127). Higher keys are ignored.
        note: u8,
        /// MIDI velocity. Zero releases the key, and 100 is nominal level.
        velocity: u8,
    },
    /// Slide the most recently picked, still-held string to a new key.
    /// The slide takes over from the automatic bend at the current pitch.
    /// The new key owns the gate. With no held string, pick normally.
    Slide {
        /// Target MIDI key (0 to 127). Higher keys are ignored.
        note: u8,
        /// Used for a fresh pick only. Zero releases the target key.
        velocity: u8,
    },
    /// Mute a held key over 42 ms.
    NoteOff(u8),
    /// Signed MIDI wheel units, -8192 to 8191, spanning two semitones each way.
    PitchBend(i16),
    /// Seven-bit MIDI CC and value. CC1 rides the upward half of the wheel.
    Control(u8, u8),
    /// Select a sound for subsequent plucks. Clamp to the published ranges.
    Program(Params),
    /// Let all held notes enter their release tails.
    AllNotesOff,
    /// Stop all sound immediately and center the wheel. Retain the program.
    Reset,
}

impl Message {
    /// Translate a pitched event and its incoming slide flag.
    #[must_use]
    pub const fn note_on(strike: wavegraph_core::midi::Note, slide: bool) -> Self {
        let note = strike.number;
        let velocity = strike.velocity;
        if slide {
            Self::Slide { note, velocity }
        } else {
            Self::NoteOn { note, velocity }
        }
    }
}

/// An allocation-free plucked guitar with `N` voices and one dry mono outlet.
///
/// # Vibrating strings
///
/// Each pick initializes four [Karplus-Strong loops](wavegraph_delay::FixedKarplusStrong).
/// The returning wave loses high frequencies faster than low frequencies.
/// A slightly faster clock on the upper bands approximates the stretched
/// partials of a stiff string. The clock follows [`Message::Slide`], the
/// pick's [`Bend`], and the player's wheel without clearing the vibration.
///
/// # Body and damping
///
/// The upper bands speak first. The lowest band blooms into the bend.
/// These gains, the small pitch kick at the pick, and the slow relaxation
/// of pitch are listening fits. They approximate an electronic guitar
/// sound without modeling a particular soundboard or pickup.
///
/// The root, body and two treble loops hold R, B, H and H samples.
/// Use the default lengths for full resolution or [`CompactGuitar`] for
/// the shorter layout. Both use the same pluck and voice allocator.
#[derive(Debug)]
pub struct GuitarVoices<
    const N: usize,
    const R: usize = 110,
    const B: usize = 188,
    const H: usize = 224,
> {
    sample_rate: f32,
    release_frames: u32,
    slide_decay: f32,
    params: Params,
    wheel: f32,
    gain: f32,
    // Rotate small indices on steals so the string histories stay in place.
    order: VoiceBank<usize, N>,
    voices: [voice::Voice<R, B, H>; N],
}

/// Four independently plucked notes in under 4 KiB. Shorter delay lines
/// use a lighter loss filter to approximate the full guitar's decay.
/// The brightest partials can differ in tuning and level.
pub type CompactGuitar = GuitarVoices<POLYPHONY, 28, 47, 56>;

/// Four-note guitar. Use [`GuitarVoices<1>`] for a monophonic lead.
pub type Guitar = GuitarVoices<POLYPHONY>;

impl<const N: usize, const R: usize, const B: usize, const H: usize> GuitarVoices<N, R, B, H> {
    /// Start with [`Params::NINE_PM`] and a centered wheel. Return `None`
    /// for an empty voice bank, a rate outside 8000 to 192000 Hz, or
    /// lengths (R, B, H) other than (110, 188, 224) or (28, 47, 56).
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        clippy::arithmetic_side_effects,
        reason = "Rates fit exactly in f32 and 192000 times 42 fits in u32."
    )]
    pub fn new(sample_rate: u32) -> Option<Self> {
        if N == 0
            || !matches!((R, B, H), (110, 188, 224) | (28, 47, 56))
            || !(8_000..=192_000).contains(&sample_rate)
        {
            return None;
        }
        // Match the default glide in wavegraph-303's VoiceParams. Model
        // pitch in semitones like the voltage across C35 (Roland TB-303
        // service notes, p. 5). For error e and time constant tau, solving
        // de/dt = -e/tau gives e(t) = e(0) exp(-t/tau). At tau = 20 ms
        // only exp(-3), about 5%, remains after 60 ms. Evaluate the decay
        // for one frame (1 / sample_rate seconds) once per instrument.
        let slide_decay = libm::expf(-1. / (0.020 * sample_rate as f32));

        // A 42 ms release lasts rate * 42 / 1000 frames. Round once
        // to the nearest whole frame, independently of the block size.
        Some(Self {
            sample_rate: sample_rate as f32,
            release_frames: (sample_rate * 42 + 500) / 1000,
            slide_decay,
            params: Params::default(),
            wheel: 0.,
            gain: 1.,
            order: VoiceBank::new(core::array::from_fn(|i| i)),
            voices: core::array::from_fn(|_| voice::Voice::silent()),
        })
    }

    /// Set the linear gain before PCM conversion. Use a value below one
    /// to reserve headroom for the sum of simultaneous plucks.
    pub fn set_output_gain(&mut self, gain: f32) {
        if (0.0..=1.0).contains(&gain) {
            self.gain = gain;
        }
    }

    /// Settings that the next note will use.
    #[must_use]
    pub const fn params(&self) -> Params {
        self.params
    }

    /// Apply a message immediately before the next frame.
    pub fn apply(&mut self, message: Message) {
        match message {
            Message::NoteOff(note)
            | Message::NoteOn { note, velocity: 0 }
            | Message::Slide { note, velocity: 0 } => {
                for voice in &mut self.voices {
                    if voice.state == VoiceState::Held(note) {
                        voice.release(self.release_frames);
                    }
                }
            }
            Message::NoteOn { note, velocity } | Message::Slide { note, velocity } => {
                if note > 127 {
                    return;
                }
                if matches!(message, Message::Slide { .. })
                    && let Some(&i) = self
                        .order
                        .slots()
                        .iter()
                        .find(|&&i| matches!(self.voices[i].state, VoiceState::Held(_)))
                {
                    self.voices[i].slide(note);
                    return;
                }
                if let Some(&mut i) = self.order.assign(note, |&i| self.voices[i].state) {
                    self.voices[i].pick(note, velocity.min(127), self.params);
                }
            }
            Message::PitchBend(value) => {
                // MIDI has one more negative step than positive. Scale each
                // side independently so center and both stops are exact.
                let v = f32::from(value.clamp(-8192, 8191));
                self.set_wheel(2. * v / if v < 0. { 8192. } else { 8191. });
            }
            Message::Control(1, value) => self.set_wheel(2. * f32::from(value.min(127)) / 127.),
            Message::Control(120, _) | Message::Reset => {
                self.wheel = 0.;
                for voice in &mut self.voices {
                    voice.state = VoiceState::Idle;
                }
            }
            Message::Control(123, _) | Message::AllNotesOff => {
                for voice in &mut self.voices {
                    voice.release(self.release_frames);
                }
            }
            Message::Control(cc, value) => {
                if let Some(d) = DESCRIPTORS.iter().find(|d| d.ccs.contains(&cc)) {
                    self.params.set(d.id, (d.from_midi)(value));
                }
            }
            Message::Program(params) => {
                self.params = Params {
                    bend: params.bend.bounded(),
                    ..params
                }
            }
        }
    }

    fn set_wheel(&mut self, semitones: f32) {
        self.wheel = semitones;
        for voice in &mut self.voices {
            voice.refresh();
        }
    }

    /// Overwrite a span of dry mono audio. Floating-point outputs preserve
    /// headroom in chords. Integer conversions saturate at the PCM rails.
    pub fn render<S: FromSample<f32>>(&mut self, output: &mut [S]) {
        for sample in output {
            let sum: f32 = self
                .voices
                .iter_mut()
                .map(|v| v.next(self.sample_rate, self.wheel, self.slide_decay))
                .sum();
            *sample = S::from_sample(sum * self.gain);
        }
    }
}

impl<S: FromSample<f32>, const N: usize, const R: usize, const B: usize, const H: usize>
    Process<Message, S> for GuitarVoices<N, R, B, H>
{
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, S>) {
        let output = &mut cx.outputs[0];
        let mut start = 0;
        for event in cx.events {
            self.render(&mut output[start..event.frame]);
            self.apply(event.message);
            start = event.frame;
        }
        self.render(&mut output[start..]);
    }
}
