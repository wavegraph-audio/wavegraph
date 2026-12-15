//! Factory sounds in picker order. The two organ banks each contain a dry
//! cycle and the same cycle with full key percussion. The player mixes those
//! frames at the note's current phase, independently for each key.

use crate::{Adsr, BANKS, Bank, Chord, DEFAULT_ENVELOPE, Mode, Scan, VoiceMode};

/// House Organ, Analog Organ, Resonant Saw, and Vocal Formants.
/// The original two WaveEdit banks remain available in [`BANKS`] order.
pub static FACTORY_BANKS: [Bank<'static>; 4] = [
    Bank::from_packed12(include_bytes!(concat!(env!("OUT_DIR"), "/house.wt12")))
        .expect("complete house frames")
        .with_organ_response(),
    Bank::from_packed12(include_bytes!(concat!(env!("OUT_DIR"), "/analog.wt12")))
        .expect("complete analog frames")
        .with_organ_response(),
    BANKS[0],
    BANKS[1],
];

/// Initial scan, amplitude, and keyboard settings for one factory bank.
/// Apply the transpose to the root before sending it to the keyboard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Preset {
    /// Panel legend.
    pub name: &'static str,
    /// Per-note scan.
    pub scan: Scan,
    /// Amplitude contour.
    pub envelope: Adsr,
    /// How a held root drives the four voices.
    pub mode: VoiceMode,
    /// Semitones added to the root.
    pub transpose: i8,
}

impl Preset {
    /// One finger plays a minor seventh starting two octaves below the key.
    /// START 40 mixes in 40/127 of the percussive frame. Its contribution
    /// falls linearly to zero over 70 ms, leaving the dry organ sustained.
    pub const HOUSE: Self = Self {
        name: "HOUSE ORGAN",
        scan: Scan {
            mode: Mode::OneShot,
            start: 40,
            end: 0,
            travel_ms: 70,
        },
        envelope: Adsr {
            attack_us: 4_000,
            decay_us: 180_000,
            sustain_percent: 92,
            release_us: 200_000,
        },
        mode: VoiceMode::Chord(Chord::MINOR_SEVENTH),
        transpose: -24,
    };

    /// The same key response with octave layers at 1x, 4x, and 8x.
    pub const ANALOG: Self = Self {
        name: "ANALOG ORGAN",
        ..Self::HOUSE
    };

    /// Manual stepped selection from the resonant saw bank.
    pub const RESONANT: Self = Self {
        name: "RESONANT SAW",
        scan: Scan::RESONANT,
        envelope: DEFAULT_ENVELOPE,
        mode: VoiceMode::Poly,
        transpose: 0,
    };

    /// A reversing sweep through the vowel bank.
    pub const VOCAL: Self = Self {
        name: "VOCAL FORMANTS",
        scan: Scan::VOCAL,
        ..Self::RESONANT
    };
}

/// Initial settings indexed like [`FACTORY_BANKS`].
pub const PRESETS: [Preset; FACTORY_BANKS.len()] = [
    Preset::HOUSE,
    Preset::ANALOG,
    Preset::RESONANT,
    Preset::VOCAL,
];
