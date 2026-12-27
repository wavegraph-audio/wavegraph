//! External control surfaces for WaveGraph.
#![doc = include_str!("../README.md")]
#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "midir")]
extern crate alloc;
#[cfg(feature = "midir")]
extern crate std;

pub mod buttons;
#[cfg(feature = "midir")]
pub mod host;
mod mapping;
pub use mapping::{Feedback, Gesture, Mapping};
mod message;
pub mod mix_ultra;
mod panel;
pub use panel::{ButtonLights, Buttons, DeckButtons, FxPad, Input, PadMode};
pub mod usb_midi;

/// A physical deck on a two-deck controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Deck {
    /// Left deck.
    A,
    /// Right deck.
    B,
}

impl Deck {
    /// Index into an application's left-to-right pair of decks.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::A => 0,
            Self::B => 1,
        }
    }
}

/// The three equalizer knobs on each mixer channel, ordered by frequency.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EqBand {
    /// Bass.
    Low,
    /// Midrange.
    Mid,
    /// Treble.
    High,
}

impl EqBand {
    /// Index into the channel's low, mid, and high settings.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// A physical jog-wheel gesture. Turns report signed relative ticks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Jog {
    /// Touch or release the top surface.
    Touch(bool),
    /// Turn the outer ring.
    Ring(i8),
    /// Turn the top surface.
    Top(i8),
}

/// An input action in the two-deck player.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Control {
    /// Toggle the deck transport on a button press.
    PlayPause(Deck),
    /// Press Shift+Play to retrigger the main cue.
    Stutter(Deck),
    /// Select or bypass the shared beat effect on this deck.
    Fx(Deck),
    /// Press or release the deck's main Cue button.
    Cue(Deck, bool),
    /// Press a performance pad in Hot Cue mode. Slots run from zero (A) to seven (H).
    HotCue {
        /// Physical deck.
        deck: Deck,
        /// Zero-based pad number.
        slot: u8,
        /// Shift+pad deletes the cue.
        clear: bool,
    },
    /// Release the physical pad, even if Shift changed while it was held.
    HotCueRelease {
        /// Physical deck.
        deck: Deck,
        /// Zero-based pad number.
        slot: u8,
    },
    /// Return to the beginning of the track and pause.
    Rewind(Deck),
    /// Touch or turn the deck's platter.
    Jog {
        /// Deck under the wheel.
        deck: Deck,
        /// Shift selects fast search.
        shifted: bool,
        /// Contact or signed motion.
        gesture: Jog,
    },
    /// Set deck tempo from a seven-bit fader position (0 fastest, 64 neutral, 127 slowest).
    Tempo(Deck, u8),
    /// Set channel volume from silence (0) to unity (127).
    Volume(Deck, u8),
    /// Set the channel filter from its absolute seven-bit knob position.
    Filter(Deck, u8),
    /// Set one channel EQ band from its absolute seven-bit knob position.
    Eq(Deck, EqBand, u8),
    /// Load the selected track into the deck.
    Load(Deck),
    /// Set the crossfader, from fully left (0) to fully right (127).
    Crossfader(u8),
    /// Move the browser selection by signed encoder steps.
    Browse(i8),
}
