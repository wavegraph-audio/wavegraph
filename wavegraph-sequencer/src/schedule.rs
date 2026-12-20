//! Play an ordered slice in musical time. The scheduler counts ticks and the
//! clock retains the exact fraction left by the last audio frame. An event
//! can fall anywhere between ticks. Only its frame offset depends on tempo.

use crate::{Beat, Clock, TICKS_PER_BEAT};
use core::fmt;
use wavegraph_core::Event;

/// A value to deliver at a musical position, relative to the first downbeat.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Timed<T> {
    /// Absolute position in quarter notes.
    pub at: Beat,
    /// Host-defined payload, for example a note, release, or parameter change.
    pub value: T,
}

impl<T> Timed<T> {
    /// Place a value at a beat position.
    #[must_use]
    pub const fn new(at: Beat, value: T) -> Self {
        Self { at, value }
    }
}

/// A schedule cannot be prepared or a block cannot be delivered in full.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduleError {
    /// An event precedes its neighbor in the input slice.
    OutOfOrder {
        /// Zero-based index of the first event that went backwards.
        index: usize,
    },
    /// The supplied event buffer cannot hold the next block.
    BufferTooSmall {
        /// Number of entries needed for the entire block.
        required: usize,
    },
}

impl fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfOrder { index } => write!(f, "event {index} precedes the previous event"),
            Self::BufferTooSmall { required } => write!(f, "block requires {required} events"),
        }
    }
}

impl core::error::Error for ScheduleError {}

/// An absolute tick plus a fraction in the clock's integer phase units.
/// Keeping them separate avoids multiplying a long timeline by the sample rate.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Position {
    tick: u64,
    phase: u32,
}

impl Position {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Beat denominators are positive and each product fits in 64 bits."
    )]
    fn at(beat: Beat, threshold: u32) -> Self {
        // A beat spans TICKS_PER_BEAT ticks. Divide the scaled numerator
        // first so even the largest u32 beat needs only 37 bits for ticks.
        let scaled = u64::from(beat.numerator()) * u64::from(TICKS_PER_BEAT);
        let denominator = u64::from(beat.denominator());
        let tick = scaled / denominator;
        let remainder = scaled % denominator;

        // One tick spans 'threshold' phase units. An integer clock reading
        // reaches r/d of a tick as soon as it reaches ceil(r * threshold / d).
        // A result of 'threshold' is due when the clock crosses the next tick.
        let phase = (remainder * u64::from(threshold)).div_ceil(denominator);
        Self {
            tick,
            phase: u32::try_from(phase).expect("at most one clock threshold"),
        }
    }
}

/// A one-shot player for borrowed events in nondecreasing beat order.
///
/// Construction validates the entire slice. Playback holds one pending
/// position and advances by spans between ticks or events. It never allocates
/// or sorts. The caller owns the slice and its output storage.
/// Pause by skipping calls to [`render`](Self::render).
#[derive(Clone, Copy, Debug)]
pub struct Scheduler<'a, T> {
    clock: Clock,
    tick: u64,
    events: &'a [Timed<T>],
    index: usize,
    next: Option<Position>,
}

impl<'a, T> Scheduler<'a, T> {
    /// Start at beat zero using the supplied clock's sample rate and tempo.
    /// Any previous clock phase is discarded. Equal positions retain input order.
    ///
    /// # Errors
    /// Returns [`ScheduleError::OutOfOrder`] if an event precedes the previous event.
    pub fn new(clock: Clock, events: &'a [Timed<T>]) -> Result<Self, ScheduleError> {
        if let Some(index) = events.windows(2).position(|pair| pair[0].at > pair[1].at) {
            return Err(ScheduleError::OutOfOrder {
                index: index.saturating_add(1),
            });
        }
        let mut player = Self {
            clock,
            tick: 0,
            events,
            index: 0,
            next: None,
        };
        player.restart();
        Ok(player)
    }

    /// Return to the first downbeat at the current tempo. The host owns
    /// sounding notes and must release them when interrupting playback.
    pub fn restart(&mut self) {
        self.clock.restart();
        // Consume the pending downbeat so tick always names the current tick.
        let _ = self.clock.take_tick();
        self.tick = 0;
        self.index = 0;
        self.next = self.next_position();
    }

    /// Set the tempo from the next frame, preserving fractional progress.
    /// Like [`Clock::set_tempo`], this clamps to 30 through 300 BPM.
    pub fn set_tempo(&mut self, bpm: u16) {
        self.clock.set_tempo(bpm);
    }

    /// The unplayed suffix in delivery order. Empty after the final event.
    #[must_use]
    pub fn remaining(&self) -> &'a [Timed<T>] {
        &self.events[self.index..]
    }

    fn next_position(&self) -> Option<Position> {
        let (_, threshold) = self.clock.phase();
        self.remaining()
            .first()
            .map(|event| Position::at(event.at, threshold))
    }

    /// Emit each group immediately before the first frame at or after its beat.
    ///
    /// The callback receives a zero-based offset in `0..frames` and all events
    /// landing on that frame, including distinct beats closer than one sample.
    /// Offsets strictly increase within a call. An event at the end of a block
    /// waits for offset zero of the next nonempty block.
    ///
    /// Supply a sink that accepts each group in full. For a fixed event buffer
    /// use [`render_into`](Self::render_into) to check capacity before delivery.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Index advances only for existing events, spans fit the block, and the last beat bounds ticks."
    )]
    pub fn render(&mut self, frames: usize, mut emit: impl FnMut(usize, &'a [Timed<T>])) {
        let mut frame = 0;
        while frame < frames {
            let Some(next) = self.next else { break };
            let now = Position {
                tick: self.tick,
                phase: self.clock.phase().0,
            };

            // A single sample can cross several targets, even across a tick.
            // Keep their input order so a slide can strike before releasing.
            if next <= now {
                let start = self.index;
                while self.next.is_some_and(|position| position <= now) {
                    self.index += 1;
                    self.next = self.next_position();
                }
                emit(frame, &self.events[start..self.index]);
                continue;
            }

            // Clock::advance already stops at the next tick. Within this tick
            // stop sooner if needed. At increment i phase units per frame,
            // the first eligible offset is ceil((target - phase) / i).
            let mut span = frames - frame;
            if next.tick == self.tick {
                let wait = (next.phase - now.phase).div_ceil(self.clock.increment());
                span = span.min(usize::try_from(wait).unwrap_or(usize::MAX));
            }
            // Count the tick immediately, even when it coincides with the
            // block boundary. The next call then starts with phase < threshold.
            frame += self.clock.advance(span);
            if self.clock.take_tick() {
                self.tick += 1;
            }
        }
    }
}

impl<T: Copy> Scheduler<'_, T> {
    /// Project the current clock to one frame without walking the intervening
    /// ticks. This keeps the capacity check bounded even for offline renders.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The clock has a positive threshold and advances less than one tick per frame."
    )]
    fn position_at(&self, offset: usize) -> Position {
        // At i phase units per frame and t units per tick, offset n adds
        // n*i units. Split n = q*t + r before multiplying to avoid overflow
        // for large buffers. The q*t frames contribute q*i whole ticks.
        let (phase, threshold) = self.clock.phase();
        let t = u64::from(threshold);
        let i = u64::from(self.clock.increment());
        let n = offset as u64;
        let whole = (n / t) * i;

        // r, i, and the starting phase are each below the u32 threshold.
        // Carry any whole ticks in the residual into the absolute position.
        let residual = (n % t) * i + u64::from(phase);
        Position {
            tick: self.tick.saturating_add(whole + residual / t),
            phase: u32::try_from(residual % t).expect("less than one tick"),
        }
    }

    /// Write a block's messages for one inlet into caller-owned storage.
    /// Pass the returned slice to [`wavegraph_core::ProcessContext`].
    ///
    /// # Errors
    /// [`ScheduleError::BufferTooSmall`] leaves both the scheduler and the
    /// buffer untouched. The caller can retry with a shorter block or more space.
    pub fn render_into<'out>(
        &mut self,
        frames: usize,
        port: usize,
        output: &'out mut [Event<T>],
    ) -> Result<&'out [Event<T>], ScheduleError> {
        // A block overflows exactly when the first event without a slot
        // is due by the last included frame. An empty block is always safe.
        let pending = self.remaining();
        if let (Some(offset), Some(excess)) = (frames.checked_sub(1), pending.get(output.len())) {
            let last = self.position_at(offset);
            let threshold = self.clock.phase().1;
            if Position::at(excess.at, threshold) <= last {
                // Even a very large simultaneous group costs only a binary
                // search on rejection. No note or release has been delivered.
                let required = pending.partition_point(|e| Position::at(e.at, threshold) <= last);
                return Err(ScheduleError::BufferTooSmall { required });
            }
        }

        let mut written = 0_usize;
        self.render(frames, |frame, group| {
            for event in group {
                output[written] = Event {
                    frame,
                    port,
                    message: event.value,
                };
                written = written.saturating_add(1);
            }
        });
        Ok(&output[..written])
    }
}

#[cfg(test)]
mod tests;
