//! Edit a contiguous range of sixteenth notes in one four-beat bar.
//! Each lane supplies its own cells, so an edit can move a complete hit
//! with its timing and articulation without touching another voice.

use core::ops::Range;

/// A nonempty selection of zero-based steps, ending before `end`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Span {
    start: u8,
    end: u8,
}

impl Span {
    /// All sixteen sixteenths.
    pub const BAR: Self = Self { start: 0, end: 16 };

    /// Select `len` steps from `start`. Reject empty or cross-bar selections.
    #[must_use]
    pub const fn new(start: u8, len: u8) -> Option<Self> {
        // Overflow saturates past the bar instead of wrapping to a valid step.
        let end = start.saturating_add(len);
        if len == 0 || end > Self::BAR.end {
            return None;
        }
        Some(Self { start, end })
    }

    /// First selected step.
    #[must_use]
    pub const fn start(self) -> u8 {
        self.start
    }

    /// Number of selected steps, between 1 and 16 inclusive.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::len_without_is_empty,
        reason = "A span always ends strictly after its start."
    )]
    pub const fn len(self) -> u8 {
        self.end - self.start
    }

    /// Selected step indices in playback order.
    #[must_use]
    pub const fn indices(self) -> Range<u8> {
        self.start..self.end
    }

    /// Move selected cells by `delta` steps, wrapping within the selection.
    /// Positive deltas move hits later and negative deltas move them earlier.
    #[allow(clippy::arithmetic_side_effects, reason = "The selection is nonempty.")]
    pub fn rotate<T>(self, cells: &mut [T; 16], delta: i8) {
        let selected = &mut cells[usize::from(self.start)..usize::from(self.end)];

        // A full turn restores the lane. Reduce the magnitude by whole turns
        // before choosing the direction, keeping even |-128| in range.
        let steps = usize::from(delta.unsigned_abs()) % selected.len();
        if delta < 0 {
            selected.rotate_left(steps);
        } else {
            selected.rotate_right(steps);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Span;

    #[test]
    fn selection_stays_within_the_bar() {
        assert_eq!(Span::new(0, 16), Some(Span::BAR));
        let last = Span::new(15, 1).expect("final step");
        assert_eq!(last.start(), 15);
        assert_eq!(last.len(), 1);
        assert_eq!(last.indices(), 15..16);

        for (start, len) in [(0, 0), (0, 17), (15, 2), (16, 1), (255, 2), (2, 255)] {
            assert_eq!(Span::new(start, len), None);
        }
    }

    #[test]
    fn rotation_wraps_hits_and_rests_only_inside_the_selection() {
        let mut lane = [None; 16];
        lane[..5].copy_from_slice(&[Some(1), Some(2), None, Some(3), Some(4)]);
        let before = lane;
        let span = Span::new(1, 3).expect("three steps");
        span.rotate(&mut lane, 1);
        assert_eq!(&lane[..5], &[Some(1), Some(3), Some(2), None, Some(4)]);
        span.rotate(&mut lane, -1);
        assert_eq!(lane, before);
    }

    #[test]
    fn rotations_ignore_whole_turns_even_at_signed_limits() {
        let mut lane = core::array::from_fn(|step| step);
        let span = Span::new(13, 3).expect("last three steps");
        span.rotate(&mut lane, i8::MIN);
        assert_eq!(&lane[13..], &[15, 13, 14]);
        span.rotate(&mut lane, i8::MAX);
        assert_eq!(&lane[13..], &[14, 15, 13]);
        let before = lane;
        span.rotate(&mut lane, -6);
        Span::BAR.rotate(&mut lane, 0);
        Span::new(0, 1).expect("one step").rotate(&mut lane, -3);
        assert_eq!(lane, before);
    }
}
