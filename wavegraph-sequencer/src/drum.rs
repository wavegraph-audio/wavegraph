//! Per-voice overrides on a timed drum clip. The instrument maps MIDI pitches
//! (including aliases) to lanes. A manual hit replaces every source strike on
//! that lane in the sixteenth. Inheriting plays the original events again.

use wavegraph_core::midi::Note;

/// What to play on one drum voice in one sixteenth.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DrumEdit {
    /// Play the source events at their written ticks and velocities.
    #[default]
    Inherit,
    /// Suppress the source strikes and their paired releases.
    Erase,
    /// Play one hit on the step boundary, retaining its written MIDI pitch.
    Hit(Note),
}

impl DrumEdit {
    /// Toggle the hit heard on this voice, including inherited strikes.
    /// An empty cell gets the new strike's pitch and velocity. Clearing a
    /// cell keeps the source muted until it is explicitly restored.
    #[must_use]
    pub const fn toggle(has_hit: bool, strike: Note) -> Self {
        if has_hit {
            Self::Erase
        } else {
            Self::Hit(strike)
        }
    }

    /// The hit supplied by this edit, if any.
    #[must_use]
    pub const fn hit(self) -> Option<Note> {
        match self {
            Self::Hit(note) => Some(note),
            Self::Inherit | Self::Erase => None,
        }
    }

    /// True when the source strikes on this voice should be suppressed.
    #[must_use]
    pub const fn overrides_source(self) -> bool {
        !matches!(self, Self::Inherit)
    }

    /// Edit one lane of a visible step. Restoring brings back its source
    /// pitches and velocities, including any alternate MIDI notes.
    pub fn apply<'a>(
        self,
        current: &'a [Note],
        source: &'a [Note],
        matches: impl Fn(u8) -> bool + Copy + 'a,
    ) -> impl Iterator<Item = Note> + 'a {
        current
            .iter()
            .copied()
            .filter(move |n| !matches(n.number))
            .chain(
                source
                    .iter()
                    .copied()
                    .filter(move |n| self == Self::Inherit && matches(n.number)),
            )
            .chain(self.hit())
    }
}

/// Inline overrides indexed in the instrument's lane order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DrumStep<const N: usize> {
    /// One override for each voice in the kit's native order.
    pub lanes: [DrumEdit; N],
}

impl<const N: usize> DrumStep<N> {
    /// All voices play the source performance.
    pub const INHERIT: Self = Self {
        lanes: [DrumEdit::Inherit; N],
    };

    /// Look up a source pitch using the instrument's MIDI map.
    #[must_use]
    pub fn for_pitch(&self, pitch: u8, lane: impl Fn(u8) -> Option<usize>) -> DrumEdit {
        lane(pitch)
            .and_then(|i| self.lanes.get(i).copied())
            .unwrap_or(DrumEdit::Inherit)
    }

    /// Project the edits onto the visible grid, retaining order within the
    /// source and leaving its timed event stream available for playback.
    pub fn notes<'a>(
        &'a self,
        source: &'a [Note],
        lane: impl Fn(u8) -> Option<usize> + 'a,
    ) -> impl Iterator<Item = Note> + 'a {
        source
            .iter()
            .copied()
            .filter(move |n| !self.for_pitch(n.number, &lane).overrides_source())
            .chain(self.lanes.iter().filter_map(|edit| edit.hit()))
    }
}
