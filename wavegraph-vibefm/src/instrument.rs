//! An instrument identifies an engine and its factory bank. A strip identifies
//! the shared fader, mute, and external note source. They vary independently.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Instrument {
    Tb303,
    Tr808,
    Tr909,
    Mono,
    Poly,
    Hoover,
    Guitar,
    Supersaw,
}

impl Instrument {
    pub(crate) const ALL: [Self; 8] = [
        Self::Tb303,
        Self::Tr808,
        Self::Tr909,
        Self::Mono,
        Self::Poly,
        Self::Hoover,
        Self::Guitar,
        Self::Supersaw,
    ];
    pub(crate) const DEFAULTS: [Self; 4] = [Self::Tb303, Self::Tb303, Self::Tr808, Self::Tr909];

    /// The subtractive instruments share the same three sound pages.
    pub(crate) const fn is_synth(self) -> bool {
        matches!(self, Self::Mono | Self::Poly)
    }

    /// Each drum lane has a single velocity. Only polyphonic instruments
    /// can store multiple independent pitches on one step.
    pub(crate) const fn polyphony(self) -> usize {
        match self {
            Self::Poly | Self::Hoover | Self::Guitar | Self::Supersaw => crate::poly::VOICES,
            _ => 1,
        }
    }

    pub(crate) const fn is_polyphonic(self) -> bool {
        self.polyphony() > 1
    }

    /// Pitched voices share the melodic grid and external root output.
    pub(crate) const fn is_melodic(self) -> bool {
        matches!(self, Self::Tb303 | Self::Mono) || self.is_polyphonic()
    }

    /// Odd-numbered strips start with the low bass line, even ones with
    /// the high answer. Kit identity never depends on the strip number.
    pub(crate) const fn model(self, ch: usize) -> usize {
        match self {
            Self::Tb303
            | Self::Mono
            | Self::Poly
            | Self::Hoover
            | Self::Guitar
            | Self::Supersaw => ch % 2,
            Self::Tr808 => 2,
            Self::Tr909 => 3,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Tb303 => "TB-303",
            Self::Tr808 => "TR-808",
            Self::Tr909 => "TR-909",
            Self::Mono => "MONOSYNTH",
            Self::Poly => "POLYSYNTH",
            Self::Hoover => "HOOVER",
            Self::Guitar => "GUITAR",
            Self::Supersaw => "SUPERSAW",
        }
    }

    pub(crate) fn browse(self, delta: i8) -> Self {
        let pos = Self::ALL
            .iter()
            .position(|&i| i == self)
            .expect("catalog entry");
        Self::ALL[pos
            .saturating_add_signed(isize::from(delta))
            .min(Self::ALL.len().saturating_sub(1))]
    }

    /// Stable storage tags are independent of picker order.
    pub(crate) const fn tag(self) -> u8 {
        match self {
            Self::Tb303 => 0,
            Self::Tr808 => 1,
            Self::Tr909 => 2,
            Self::Mono => 3,
            Self::Poly => 4,
            Self::Hoover => 5,
            Self::Guitar => 6,
            Self::Supersaw => 7,
        }
    }

    pub(crate) fn from_tag(tag: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|i| i.tag() == tag)
    }
}

/// A rapid change back to the previous instrument still cuts its old notes,
/// even when the audio thread sees only the last assignment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Assignment {
    pub(crate) instrument: Instrument,
    pub(crate) generation: u32,
}

impl Assignment {
    pub(crate) fn initial() -> [Self; 4] {
        Instrument::DEFAULTS.map(|instrument| Self {
            instrument,
            generation: 0,
        })
    }

    pub(crate) fn change(&mut self, instrument: Instrument) {
        self.instrument = instrument;
        self.generation = self.generation.wrapping_add(1);
    }
}
