//! Beat-synchronized replay of slices from the preceding cycle.

use crate::{BeatClock, BeatFx};
use wavegraph_core::sample::I24;

/// A mono insert that repeats, reverses and reorders the previous beat division.
///
/// The processor continuously captures dry input, even in bypass. In each cycle
/// it plays the first quarter forward twice, the last quarter backward, then the
/// second quarter forward. If the cycle is not divisible by four, the final
/// slice continues forward for the extra frames. Short ramps smooth wet splices.
///
/// Supply two PCM16 samples of history per frame of the longest selected cycle.
/// Use a pair of processors with identical timing messages for stereo. For a
/// quarter beat at 120 BPM and 44.1 kHz, each channel needs 11,026 samples.
/// Steady bypass, missing timing, a cycle outside the storage limits and incomplete
/// initial capture all pass the original Q23 input through unchanged.
#[derive(Debug)]
pub struct Scatter<'a> {
    history: &'a mut [i16],
    rate: (u32, u32),
    clock: Option<BeatClock>,
    cycle: usize,
    position: usize,
    write_base: usize,
    from_start: bool,
    ready: bool,
    enabled: bool,
    was_wet: bool,
    last: I24,
    last_input: Option<i16>,
    hold_position: bool,
    ramp_from: i32,
    ramp_shift: u32,
    ramp_left: u8,
}

impl<'a> Scatter<'a> {
    /// Borrow two capture banks. Starts bypassed with no clock. At least eight
    /// samples and a nonzero sample rate are required.
    #[must_use]
    pub fn new(history: &'a mut [i16], rate_hz: u32) -> Option<Self> {
        Self::with_rate(history, (rate_hz, 1))
    }

    /// Construct with the exact hardware frame rate (numerator, denominator).
    #[must_use]
    pub fn with_rate(history: &'a mut [i16], rate: (u32, u32)) -> Option<Self> {
        if history.len() < 8 || rate.0 == 0 || rate.1 == 0 {
            return None;
        }
        Some(Self {
            history,
            rate,
            clock: None,
            cycle: 0,
            position: 0,
            write_base: 0,
            from_start: true,
            ready: false,
            enabled: false,
            was_wet: false,
            last: I24::default(),
            last_input: None,
            hold_position: false,
            ramp_from: 0,
            ramp_shift: 0,
            ramp_left: 0,
        })
    }

    /// Switch between captured slices and dry audio with a short splice ramp.
    /// Either setting continues recording while the selected cycle fits.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    fn restart(&mut self, position: usize) {
        self.position = position;
        self.write_base = 0;
        self.from_start = position == 0;
        self.ready = false;
        self.was_wet = false;
        self.last_input = None;
        self.hold_position = false;
        self.ramp_left = 0;
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "A slice cannot exceed isize::MAX bytes; multiplying in u128 accommodates a Q32 fraction."
    )]
    pub(super) fn anchor(&mut self, phase: u32) {
        let position = ((u128::from(phase) * self.cycle as u128 + (1 << 31)) >> 32) as usize;
        let position = if position == self.cycle { 0 } else { position };
        self.hold_position = false;
        if position == self.position {
            return;
        }
        // The external transport can cross a fractional frame boundary one
        // sample earlier or later than the rounded capture length. Duplicate
        // one sample at that edge so both banks keep their musical position.
        if let Some(previous) = self.last_input {
            let ahead = (self.position + 1 == position)
                || (self.position + 1 == self.cycle && position == 0);
            if ahead {
                self.history[self.write_base + self.position] = previous;
                self.advance();
                return;
            }
            let behind = (position + 1 == self.position)
                || (position + 1 == self.cycle && self.position == 0);
            if behind {
                self.hold_position = true;
                return;
            }
        }
        self.restart(position);
    }

    pub(super) fn set_clock(&mut self, clock: BeatClock) {
        self.sync(clock, None);
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Each cursor stays within one of two banks"
    )]
    fn advance(&mut self) {
        self.position += 1;
        if self.position == self.cycle {
            self.position = 0;
            self.write_base = self.cycle - self.write_base;
            self.ready = self.from_start;
            self.from_start = true;
        }
    }

    /// Capture one Q23 input frame and return its dry or rearranged output.
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "Both banks fit history, position stays inside its bank, and Q23 shifted right by eight fits i16. Ramp weights sum to at most sixteen."
    )]
    pub fn tick(&mut self, sample: I24) -> I24 {
        if self.cycle == 0 {
            self.last = sample;
            return sample;
        }

        let captured = (sample.inner() >> 8) as i16;
        self.history[self.write_base + self.position] = captured;
        self.last_input = Some(captured);
        let wet = self.enabled && self.ready;
        let (target, splice) = if wet {
            let quarter = self.cycle / 4;
            let (offset, start) = if self.position < quarter {
                (self.position, 0)
            } else if self.position < 2 * quarter {
                (self.position - quarter, quarter)
            } else if self.position < 3 * quarter {
                (self.cycle - 1 - (self.position - 2 * quarter), 2 * quarter)
            } else {
                (self.position - 2 * quarter, 3 * quarter)
            };
            let base = self.cycle - self.write_base;
            (
                i32::from(self.history[base + offset]) << 8,
                self.position == start,
            )
        } else {
            (sample.inner(), false)
        };
        if self.was_wet != wet || splice {
            self.ramp_from = self.last.inner();
            self.ramp_left = (1 << self.ramp_shift) - 1;
        }
        let output = if self.ramp_left == 0 {
            I24::new_unchecked(target)
        } else {
            let value = target
                + (((self.ramp_from - target) * i32::from(self.ramp_left)) >> self.ramp_shift);
            self.ramp_left -= 1;
            I24::new_unchecked(value)
        };
        self.was_wet = wet;
        self.last = output;
        if self.hold_position {
            self.hold_position = false;
        } else {
            self.advance();
        }
        output
    }

    /// Apply the insert to a span in place. Block boundaries do not reset timing.
    pub fn process_in_place(&mut self, samples: &mut [I24]) {
        for sample in samples {
            *sample = self.tick(*sample);
        }
    }
}

impl BeatFx for Scatter<'_> {
    /// Set the cycle length to one selected beat division (rounded to frames).
    /// A new length or a phase jump greater than one frame starts fresh capture.
    /// Supply the transport phase at the start of each span to follow fractional
    /// frame timing without interrupting capture.
    fn sync(&mut self, clock: BeatClock, phase: Option<u32>) {
        if self.clock != Some(clock) {
            self.clock = Some(clock);
            let cycle = clock
                .beats
                .frames(clock.bpm, self.rate)
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| (4..=self.history.len() / 2).contains(&n))
                .unwrap_or(0);
            if cycle != self.cycle {
                self.cycle = cycle;
                self.restart(0);
                // Up to 16 frames, roughly 1/3 ms, and at most 1/8 of a slice.
                let rate_limit = self.rate.0.checked_div(self.rate.1).unwrap_or(0) / 3000;
                let ramp = (cycle / 32).min(rate_limit as usize).clamp(1, 16);
                self.ramp_shift = ramp.ilog2();
            }
        }
        if let Some(phase) = phase {
            self.anchor(phase);
        }
    }
}
