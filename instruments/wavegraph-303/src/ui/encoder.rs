//! The compact 303 faceplate and its physical encoder scales.
//!
//! [`Knob::PANEL`] gives the printed order. Its four middle dials, Cutoff,
//! Resonance, Env Mod, and Decay, are directly bound to the numbered
//! encoders. [`Knob::ALL`] gives the storage order of the eight settings.
//! Each [`Cell`] carries the binding beside the geometry so labels, pointers,
//! and encoder input agree on which knob occupies the tile.
//!
//! # From a detent to a native voice setting
//!
//! [`Knob::turn`] moves one position per click for fine edits. On the
//! four live dials, [`Knob::turn_direct`] moves 1/20 of the dial per click.
//! [`Knob::message`] converts the resulting position to native units.
//!
//! | Knob | Fine scale |
//! | --- | --- |
//! | Cutoff | 43 frequencies from 63 to 8000 Hz, roughly one sixth of an octave per click. See [`super::cutoff::ENCODER_HZ`]. |
//! | Resonance and Accent | 0 to 100%, one percentage point per click. |
//! | Env Mod | 0 to 72 semitones, converted to octaves. |
//! | Decay | 50 to 2000 ms, in 10 ms steps. |
//! | Tuning | -1200 to +1200 cents, in 10 cent steps, with concert pitch at detent 120. |
//! | Attack | 18 entries in [`ATTACK_US`], from zero to 60 ms, including 1.5 ms. |
//! | Overdrive | 0 to 36, divided by 36 for the drive amount. |
//!
//! [`Knob::from_message`] recovers the closest detent when a performer takes
//! over a knob set by a preset or automation. [`Knob::indication`] draws
//! the retained detent and, when supplied, a separate marker for the
//! seven-bit automation value. Reading the two pointers leaves ownership
//! and the sounding control alone.

use crate::{Destination, Message, Parameter};
use wavegraph_ui::{Dial, DialColors, Point, dial_pointer};

/// Clicks from one stop to the other on each live dial.
pub const SWEEP_CLICKS: u16 = 20;

/// A retained encoder position in twentieths of a fine step.
///
/// For example, Cutoff spans 42 fine steps. Each live click adds 42
/// twentieths, so twenty clicks traverse the whole scale. Round only
/// for the readout and the voice, keeping the fraction for the next turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Position(u16);

impl Position {
    /// Start at a fine step, for example after a preset or MIDI edit.
    #[must_use]
    pub const fn new(detent: u8) -> Self {
        Self(detent as u16 * SWEEP_CLICKS)
    }

    /// Nearest fine step on the underlying knob scale.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "Positions range from zero to 255 * 20, rounded back to a byte."
    )]
    pub const fn detent(self) -> u8 {
        ((self.0 + SWEEP_CLICKS / 2) / SWEEP_CLICKS) as u8
    }
}

impl From<u8> for Position {
    fn from(detent: u8) -> Self {
        Self::new(detent)
    }
}

/// Width of a stock dial cell on the 240-pixel panel.
pub const CELL_WIDTH: u16 = 40;
/// Height of a cell including its legend.
pub const CELL_HEIGHT: u16 = 31;
/// The overdrive dial needs a wider cell for its legend.
pub const DRIVE_WIDTH: u16 = 56;

/// Attack positions in microseconds, with fine steps around the stock 1.5 ms attack.
pub const ATTACK_US: [u16; 18] = [
    0, 250, 500, 750, 1000, 1500, 2000, 3000, 4000, 6000, 8000, 10_000, 15_000, 20_000, 30_000,
    40_000, 50_000, 60_000,
];

/// One tile, relative to the first row of dials.
#[derive(Clone, Copy, Debug)]
pub struct Cell {
    /// Control drawn in this tile.
    pub knob: Knob,
    /// Left of the tile.
    pub x: u16,
    /// Top of the tile.
    pub y: u16,
    /// Width including its legend.
    pub width: u16,
    /// Index of the directly mapped encoder, when present.
    pub encoder: Option<usize>,
}

impl Cell {
    /// Center of the dial cap within the tile.
    #[must_use]
    pub fn center(self) -> Point {
        Point::new(i32::from(self.width / 2), 11)
    }
}

/// Walk the authored encoder faceplate in screen order.
pub fn cells() -> impl Iterator<Item = Cell> {
    (0u8..).zip(Knob::PANEL).map(|(i, knob)| {
        let (x, y, width) = if i < Knob::LOWER_ROW_START {
            (CELL_WIDTH.saturating_mul(u16::from(i)), 0, CELL_WIDTH)
        } else if i == Knob::LOWER_ROW_START {
            (0, CELL_HEIGHT + 1, DRIVE_WIDTH)
        } else {
            (DRIVE_WIDTH, CELL_HEIGHT + 1, CELL_WIDTH)
        };
        Cell {
            knob,
            x,
            y,
            width,
            encoder: i.checked_sub(1).filter(|&index| index < 4).map(usize::from),
        }
    })
}

/// The cap follows the retained control. A separate marker follows clip playback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Indication {
    /// Pointer offset from the cap center.
    pub pointer: Point,
    /// Top-left of the automation marker, relative to that center.
    pub marker: Option<Point>,
}

impl Indication {
    /// The encoder presentation uses a one-pixel logical scale. Hosts supply
    /// the colors after applying focus, shading, and display quantization.
    #[must_use]
    pub fn dial<C>(self, center: Point, colors: DialColors<C>) -> Dial<C> {
        Dial {
            center,
            scale: 1,
            pointer: self.pointer,
            colors,
        }
    }
}

/// A rotary control on the 303 encoder faceplate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Knob {
    /// Filter cutoff.
    Cutoff,
    /// Filter resonance.
    Resonance,
    /// Filter envelope depth.
    EnvMod,
    /// Filter envelope decay.
    Decay,
    /// Oscillator tuning.
    Tuning,
    /// Amplitude envelope attack.
    Attack,
    /// Accent amount.
    Accent,
    /// Post-VCA drive.
    Overdrive,
}

impl Knob {
    /// Storage order of the retained panel detents.
    pub const ALL: [Self; 8] = [
        Self::Cutoff,
        Self::Resonance,
        Self::EnvMod,
        Self::Decay,
        Self::Tuning,
        Self::Attack,
        Self::Accent,
        Self::Overdrive,
    ];

    /// Parameter edited by this dial.
    #[must_use]
    pub const fn parameter(self) -> Parameter {
        match self {
            Self::Cutoff => Parameter::Cutoff,
            Self::Resonance => Parameter::Resonance,
            Self::EnvMod => Parameter::EnvMod,
            Self::Decay => Parameter::Decay,
            Self::Tuning => Parameter::Tuning,
            Self::Attack => Parameter::Attack,
            Self::Accent => Parameter::Accent,
            Self::Overdrive => Parameter::Overdrive,
        }
    }

    /// Index of the first dial below the six original controls in [`Self::PANEL`].
    pub const LOWER_ROW_START: u8 = 6;

    /// The six original dials, then Overdrive and Attack on the row below.
    pub const PANEL: [Self; 8] = [
        Self::Tuning,
        Self::Cutoff,
        Self::Resonance,
        Self::EnvMod,
        Self::Decay,
        Self::Accent,
        Self::Overdrive,
        Self::Attack,
    ];

    /// The four middle dials are wired to the numbered encoders in both 303 views.
    #[must_use]
    pub fn direct() -> &'static [Self] {
        &Self::PANEL[1..5]
    }

    /// Modulation destination associated with this dial.
    #[must_use]
    pub const fn destination(self) -> Destination {
        match self {
            Self::Cutoff => Destination::Cutoff,
            Self::Resonance => Destination::Resonance,
            Self::EnvMod => Destination::EnvMod,
            Self::Decay => Destination::Decay,
            Self::Tuning => Destination::Pitch,
            Self::Attack => Destination::Attack,
            Self::Accent => Destination::Accent,
            Self::Overdrive => Destination::Overdrive,
        }
    }

    /// Dial associated with a modulation destination, if present.
    #[must_use]
    pub fn from_destination(destination: Destination) -> Option<Self> {
        Some(match destination {
            Destination::Cutoff => Self::Cutoff,
            Destination::Resonance => Self::Resonance,
            Destination::EnvMod => Self::EnvMod,
            Destination::Decay => Self::Decay,
            Destination::Pitch => Self::Tuning,
            Destination::Attack => Self::Attack,
            Destination::Accent => Self::Accent,
            Destination::Overdrive => Self::Overdrive,
            _ => return None,
        })
    }

    /// Inclusive bounds in encoder detents.
    #[must_use]
    pub const fn limits(self) -> (u8, u8) {
        match self {
            Self::Cutoff => (0, 42),
            Self::Resonance => (0, super::resonance::MAX_PERCENT),
            Self::Accent => (0, 100),
            Self::EnvMod => (0, 72),
            Self::Decay => (5, 200),
            Self::Tuning => (0, 240),
            Self::Attack => (0, 17),
            Self::Overdrive => (0, 36),
        }
    }

    /// Move one position per click for fine edits.
    #[must_use]
    pub fn turn(self, current: u8, delta: i8) -> u8 {
        let (min, max) = self.limits();
        current.saturating_add_signed(delta).clamp(min, max)
    }

    /// Move one twentieth of the dial per click, relative to the last edit.
    /// The other controls retain their ordinary fine steps.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "At most 255 * 20 + 128 * 255 fits i32. Both stops fit u16."
    )]
    pub fn turn_direct(self, current: Position, delta: i8) -> Position {
        if !Self::direct().contains(&self) {
            return Position::new(self.turn(current.detent(), delta));
        }
        let (min, max) = self.limits();
        let next = i32::from(current.0) + i32::from(delta) * i32::from(max - min);
        let lo = i32::from(Position::new(min).0);
        let hi = i32::from(Position::new(max).0);
        Position(next.clamp(lo, hi) as u16)
    }

    /// Native DSP setting for a physical encoder position.
    #[must_use]
    pub fn message(self, detent: u8) -> Message {
        let (lo, hi) = self.limits();
        let detent = detent.clamp(lo, hi);
        let value = f32::from(detent);
        match self {
            Self::Cutoff => super::cutoff::Change::from_encoder(detent).message(),
            Self::Resonance => super::resonance::from_encoder(detent),
            Self::EnvMod => Message::EnvOctaves(value / 12.0),
            Self::Decay => Message::DecaySeconds(value / 100.0),
            Self::Tuning => {
                let cents = i16::from(detent).saturating_sub(120).saturating_mul(10);
                Message::TuningSemitones(f32::from(cents) / 100.0)
            }
            Self::Attack => {
                Message::AttackSeconds(f32::from(ATTACK_US[usize::from(detent)]) / 1_000_000.0)
            }
            Self::Accent => Message::Accent(value / 100.0),
            Self::Overdrive => Message::Overdrive(value / 36.0),
        }
    }

    /// Locate a valid sounding control on its physical encoder scale. This
    /// lets the first detent after a preset or clip change start at that value.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Only valid rotary controls reach these conversions. An encoder position fits u8, and Hz and microseconds fit u16."
    )]
    pub fn from_message(message: Message) -> Option<(Self, u8)> {
        if !message.is_valid() {
            return None;
        }
        let (knob, position) = match message {
            Message::CutoffHz(hz) => {
                return Some((
                    Self::Cutoff,
                    super::cutoff::encoder_detent((hz + 0.5) as u16),
                ));
            }
            Message::AttackSeconds(s) => {
                let us = (1_000_000.0 * s + 0.5) as u16;
                // At an exact midpoint, visiting the larger setting first
                // gives this table the same upward tie break as cutoff.
                let nearest = ATTACK_US
                    .iter()
                    .enumerate()
                    .rev()
                    .min_by_key(|(_, v)| us.abs_diff(**v))?;
                return Some((Self::Attack, nearest.0 as u8));
            }
            Message::Resonance(v) => (Self::Resonance, v * 100.0),
            Message::EnvOctaves(v) => (Self::EnvMod, v * 12.0),
            Message::DecaySeconds(v) => (Self::Decay, v * 100.0),
            Message::TuningSemitones(v) => (Self::Tuning, 120.0 + v * 10.0),
            Message::Accent(v) => (Self::Accent, v * 100.0),
            Message::Overdrive(v) => (Self::Overdrive, v * 36.0),
            _ => return None,
        };
        let (lo, hi) = knob.limits();
        Some((knob, ((position + 0.5) as u8).clamp(lo, hi)))
    }

    /// Read both indicators without producing an edit or taking ownership.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "Seven-bit controller values scaled to at most 240 detents fit u16. Dial offsets are at most 13 pixels."
    )]
    pub fn indication(self, position: impl Into<Position>, automation: Option<u8>) -> Indication {
        let (min, max) = self.limits();
        let range = max - min;
        let pointer = |offset: Position| {
            if Self::direct().contains(&self) {
                sweep_pointer(offset, range)
            } else {
                dial_pointer(offset.detent(), range)
            }
        };

        // Cutoff's MIDI and encoder anchors use different frequencies. Put
        // its automation marker on the encoder scale by looking up Hz first.
        let marker = automation.filter(|&midi| midi <= 127).map(|midi| {
            let value = if self == Self::Cutoff {
                super::cutoff::encoder_detent(Parameter::MIDI_CUTOFF[usize::from(midi)])
            } else {
                ((u16::from(midi) * u16::from(range) + 63) / 127) as u8
            };
            let tip = pointer(Position::new(value));
            Point::new(tip.x * 13 / 7 - 1, tip.y * 11 / 7)
        });

        let offset = position.into().0.saturating_sub(Position::new(min).0);
        Indication {
            pointer: pointer(Position(offset)),
            marker,
        }
    }

    /// Look up a dial using the instrument's controller mapping.
    #[must_use]
    pub fn from_cc(cc: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.parameter().cc() == cc)
    }

    /// Nine-byte uppercase legend padded for the hardware readout.
    #[must_use]
    pub fn name(self) -> &'static [u8; 9] {
        match self {
            Self::Cutoff => b"CUTOFF   ",
            Self::Resonance => b"RESONANCE",
            Self::EnvMod => b"ENVMOD   ",
            Self::Decay => b"DECAY    ",
            Self::Tuning => b"TUNING   ",
            Self::Attack => b"ATTACK   ",
            Self::Accent => b"ACCENT   ",
            Self::Overdrive => b"OVERDRIVE",
        }
    }
}

// One pointer angle for each live click, including both stops.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "All dial ranges are nonzero and 255 * 20 + 127 fits u16."
)]
fn sweep_pointer(offset: Position, range: u8) -> Point {
    const TIPS: [(i8, i8); SWEEP_CLICKS as usize + 1] = [
        (-5, 5),
        (-6, 4),
        (-7, 2),
        (-7, 1),
        (-7, -1),
        (-6, -3),
        (-6, -4),
        (-5, -5),
        (-3, -6),
        (-2, -7),
        (0, -7),
        (2, -7),
        (3, -6),
        (5, -5),
        (6, -4),
        (6, -3),
        (7, -1),
        (7, 1),
        (7, 2),
        (6, 4),
        (5, 5),
    ];
    let range = u16::from(range);
    let index = ((offset.0 + range / 2) / range).min(SWEEP_CLICKS);
    let (x, y) = TIPS[usize::from(index)];
    Point::new(i32::from(x), i32::from(y))
}
