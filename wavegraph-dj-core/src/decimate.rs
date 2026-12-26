//! Integer half-band decimation for high-rate, mono deck input.
//!
//! Keep the motor, cue points, waveform analysis, and audio queue in
//! 44.1 or 48 kHz frames. For double and quadruple rates, low-pass
//! before discarding alternate samples. Retain state across packets.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Ring indices are masked to five bits and the FIR sum fits i32."
)]

/// One 2:1 stage. The ring contains PCM16 samples before decimation.
#[derive(Clone, Copy, Debug)]
struct Half {
    ring: [i16; 32],
    head: usize,
    first: bool,
    skip: bool,
}

impl Half {
    const fn new(skip: bool) -> Self {
        Self {
            ring: [0; 32],
            head: 0,
            first: true,
            skip,
        }
    }

    fn push(&mut self, x: i16) -> Option<i16> {
        // Extend the first sample backward at a discontinuity. Each stage
        // has a fixed group delay of 15 of its input frames. Never pad a
        // packet boundary, which would introduce a click at every block.
        if self.first {
            self.ring.fill(x);
            self.first = false;
        }
        self.head = (self.head + 1) & 31;
        self.ring[self.head] = x;
        self.skip = !self.skip;
        if !self.skip {
            return None;
        }

        // Ideal cutoff at one quarter of the input sample rate gives
        // h[k] = sin(pi*k/2)/(pi*k), h[0] = 1/2. Apply a Blackman window
        // 0.42 + 0.5*cos(pi*k/15) + 0.08*cos(2*pi*k/15). Even taps
        // vanish and k = +/-15 lies at the window edge. Scale one side
        // to sum to 4096, round, and correct the innermost pair for DC.
        // The absolute coefficient sum is 23612, so even the worst
        // partial sum plus the Q14 rounding bias fits signed i32.
        const SIDE: [i32; 7] = [5123, -1476, 657, -294, 116, -37, 7];
        let mid = self.head + 32 - 15;
        let mut sum = i32::from(self.ring[mid & 31]) * 8192;
        for (i, weight) in SIDE.into_iter().enumerate() {
            let k = 2 * i + 1;
            let left = i32::from(self.ring[(mid - k) & 31]);
            let right = i32::from(self.ring[(mid + k) & 31]);
            sum += (left + right) * weight;
        }

        // Negative lobes can overshoot either PCM rail.
        let y = ((sum + 8192) >> 14).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
        i16::try_from(y).ok()
    }
}

/// A cascade of one or two stages, owned by a single reader.
#[derive(Clone, Copy, Debug)]
pub struct Decimator {
    first: Half,
    second: Half,
}

impl Decimator {
    /// Start at a packet boundary. Pass zero at the beginning of a track
    /// or the saved phase when restoring a packet before a seek target.
    #[must_use]
    pub const fn new(phase: u8) -> Self {
        Self {
            first: Half::new(phase & 1 != 0),
            second: Half::new(phase & 2 != 0),
        }
    }

    /// Number of input frames before the next output. Each skipped
    /// second-stage sample spans two original frames.
    #[must_use]
    pub fn phase(&self) -> u8 {
        u8::from(self.first.skip) + 2 * u8::from(self.second.skip)
    }

    /// Push one PCM16 sample. Choose 4:1 for 176.4 or 192 kHz, or 2:1
    /// for 88.2 or 96 kHz. Use one ratio until the next reset.
    pub fn push(&mut self, sample: i16, quarter: bool) -> Option<i16> {
        let half = self.first.push(sample)?;
        if quarter {
            self.second.push(half)
        } else {
            Some(half)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_packet_edges_preserve_dc_and_restart_phase() {
        for factor in [2_usize, 4] {
            let mut d = Decimator::new(0);
            for i in 0..4099 {
                let phase = usize::from(d.phase());
                assert_eq!((i + phase) % factor, 0);
                let mut restored = Decimator::new(d.phase());
                let sample = d.push(i16::MIN, factor == 4);
                assert_eq!(sample, (i % factor == 0).then_some(i16::MIN));
                assert_eq!(sample, restored.push(i16::MIN, factor == 4));
                assert_eq!(d.phase(), restored.phase());
            }
        }
    }

    #[test]
    fn alternating_rails_do_not_fold_into_a_dc_signal() {
        for quarter in [false, true] {
            let mut d = Decimator::new(0);
            for i in 0..512 {
                let x = if i % 2 == 0 { 30_000 } else { -30_000 };
                if let Some(y) = d.push(x, quarter)
                    && i > 96
                {
                    assert_eq!(y, 0);
                }
            }
        }
    }
}
