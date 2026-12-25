//! A deck has a master cue and eight independent hot cues. An audition
//! remembers which button owns the return trip. PLAY gives up that return
//! trip without moving the needle. The player supplies its own clock and
//! applies the resulting transport change to its own audio backend.
#![no_std]
#![forbid(unsafe_code)]

/// Turn a seven-bit tempo fader into a signed offset in the player's units.
/// Use 80 for tenths of a percent or 800 for basis points at +/-8%.
#[must_use]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "127 times an i16 fits i32. Each span is positive."
)]
pub fn tempo(value: u8, limit: i16) -> i16 {
    // The center detent is 64. The two halves have different lengths.
    // Round a magnitude once, before restoring the direction of travel.
    let offset = 64 - i32::from(value.min(127));
    let span = if offset > 0 { 64 } else { 63 };
    let magnitude = (offset.abs() * i32::from(limit.max(0)) + span / 2) / span;
    i16::try_from(offset.signum() * magnitude).unwrap_or_default()
}

/// A physical cue key. Hot cues are numbered from zero through seven.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    /// Main transport CUE.
    Master,
    /// A hot cue pad. Out-of-range indices are ignored.
    Pad(u8),
}

impl Key {
    fn index(self) -> Option<usize> {
        match self {
            Self::Master => Some(0),
            Self::Pad(n @ 0..=7) => Some(usize::from(n.saturating_add(1))),
            _ => None,
        }
    }
}

/// A discontinuity requested by a cue gesture, in the source's own units.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Jump {
    /// Position to seek to, including zero.
    pub target: u64,
    /// Run the motor once the destination is ready.
    pub playing: bool,
}

/// One set of markers per loaded record. Empty and frame zero are distinct.
/// The button bitmap suppresses repeat note-ons until the matching release.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cues {
    positions: [u64; 9],
    occupied: u16,
    down: u16,
    preview: Option<Key>,
}

impl Cues {
    /// Loading another track discards all markers and pending releases.
    pub const EMPTY: Self = Self {
        positions: [0; 9],
        occupied: 0,
        down: 0,
        preview: None,
    };

    fn at(&self, i: usize) -> Option<u64> {
        (self.occupied & (1 << i) != 0).then_some(self.positions[i])
    }

    /// Main cue, if explicitly set.
    #[must_use]
    pub fn master(&self) -> Option<u64> {
        self.at(0)
    }

    /// Position stored on one of the eight pads.
    #[must_use]
    pub fn hot(&self, slot: u8) -> Option<u64> {
        self.at(Key::Pad(slot).index()?)
    }

    /// Decoder bookmark order, master first and then pads A through H.
    #[must_use]
    pub fn markers(&self) -> [Option<u64>; 9] {
        core::array::from_fn(|i| self.at(i))
    }

    /// A release will stop playback unless PLAY intervenes.
    #[must_use]
    pub fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// Press PLAY. A preview becomes continuous at the current sample.
    /// Otherwise toggle the motor.
    #[must_use]
    pub fn play(&mut self, playing: bool) -> bool {
        self.preview.take().is_some() || !playing
    }

    /// An external rewind or stop supersedes any pending return.
    pub fn cancel(&mut self) {
        self.preview = None;
    }

    /// Apply a key press at the last audible position. Setting a marker
    /// leaves the current decoder and play state alone. When two held
    /// pads overlap, the newest recall takes ownership of the preview.
    #[must_use]
    pub fn press(&mut self, key: Key, playing: bool, position: u64) -> Option<Jump> {
        let i = key.index()?;
        let bit = 1 << i;
        if self.down & bit != 0 {
            return None;
        }
        self.down |= bit;

        if key == Key::Master && playing {
            self.cancel();
            return Some(Jump {
                target: self.master().unwrap_or(0),
                playing: false,
            });
        }

        // CUE relocates when the paused needle is elsewhere. A populated
        // pad always recalls its own point, even from another position.
        if let Some(target) = self.at(i)
            && (key != Key::Master || position == target)
        {
            if !playing || self.previewing() {
                self.preview = Some(key);
            }
            return Some(Jump {
                target,
                playing: true,
            });
        }
        self.occupied |= bit;
        self.positions[i] = position;
        None
    }

    /// Release only the audition started by this key.
    #[must_use]
    pub fn release(&mut self, key: Key) -> Option<Jump> {
        let i = key.index()?;
        self.down &= !(1 << i);
        if self.preview != Some(key) {
            return None;
        }
        self.preview = None;
        Some(Jump {
            target: self.at(i)?,
            playing: false,
        })
    }

    /// SHIFT plus a pad clears it. End its preview before discarding
    /// the target so deleting a held pad cannot leave the deck running.
    #[must_use]
    pub fn clear(&mut self, slot: u8) -> Option<Jump> {
        let key = Key::Pad(slot);
        let i = key.index()?;
        let jump = self.release(key);
        self.occupied &= !(1 << i);
        jump
    }

    /// Release all physical keys after a gap in the input stream. Retain
    /// the record's markers and keep continuous playback running.
    #[must_use]
    pub fn disconnect(&mut self) -> Option<Jump> {
        self.down = 0;
        self.release(self.preview?)
    }
}

#[cfg(test)]
mod tests {
    use super::{Cues, Jump, Key::*, tempo};

    #[test]
    fn center_is_exact_and_both_halves_are_monotone() {
        for limit in [80, 800] {
            assert_eq!([0, 64, 127].map(|v| tempo(v, limit)), [limit, 0, -limit]);
            for v in 1..=127 {
                assert!(tempo(v, limit) <= tempo(v.saturating_sub(1), limit));
            }
        }
    }

    #[test]
    fn master_at_zero_is_distinct_from_no_cue_and_can_move() {
        let mut c = Cues::EMPTY;
        assert_eq!(c.master(), None);
        assert_eq!(c.press(Master, false, 0), None);
        assert_eq!(c.master(), Some(0));
        assert_eq!(c.press(Master, false, 5), None);
        assert_eq!(c.release(Master), None);
        assert_eq!(c.press(Master, false, 55), None);
        assert_eq!(c.release(Master), None);
        assert_eq!(c.master(), Some(55));
        assert_eq!(
            c.press(Master, true, 99),
            Some(Jump {
                target: 55,
                playing: false
            })
        );
    }

    #[test]
    fn play_owns_the_motor_after_latching_any_preview() {
        for key in core::iter::once(Master).chain((0..8).map(Pad)) {
            for latch in [false, true] {
                let mut c = Cues::EMPTY;
                assert_eq!(c.press(key, false, 20), None);
                assert_eq!(c.release(key), None);
                assert_eq!(
                    c.press(key, false, 20),
                    Some(Jump {
                        target: 20,
                        playing: true
                    })
                );
                assert!(c.previewing());
                if latch {
                    assert!(c.play(true));
                }
                assert_eq!(
                    c.release(key),
                    (!latch).then_some(Jump {
                        target: 20,
                        playing: false
                    })
                );
                assert!(!c.previewing());
                assert_eq!(c.release(key), None);
            }
        }
    }

    #[test]
    fn live_retrigger_never_stops_continuous_playback() {
        let mut c = Cues::EMPTY;
        assert_eq!(c.press(Pad(0), true, 400), None);
        assert_eq!(c.release(Pad(0)), None);
        for _ in 0..4 {
            assert_eq!(
                c.press(Pad(0), true, 500),
                Some(Jump {
                    target: 400,
                    playing: true
                })
            );
            assert_eq!(c.release(Pad(0)), None);
        }
        assert_eq!(c.master(), None);
    }

    #[test]
    fn newest_pad_owns_the_return_even_if_the_first_is_still_held() {
        for first in [0, 1] {
            let mut c = Cues::EMPTY;
            for slot in 0..2 {
                assert_eq!(c.press(Pad(slot), false, u64::from(slot)), None);
                assert_eq!(c.release(Pad(slot)), None);
            }
            assert!(c.press(Pad(0), false, 50).is_some());
            assert!(c.press(Pad(1), true, 51).is_some());
            let stop = Some(Jump {
                target: 1,
                playing: false,
            });
            assert_eq!(c.release(Pad(first)), if first == 1 { stop } else { None });
            assert_eq!(c.disconnect(), if first == 0 { stop } else { None });
            assert_eq!(c.hot(1), Some(1));
        }
    }
}
