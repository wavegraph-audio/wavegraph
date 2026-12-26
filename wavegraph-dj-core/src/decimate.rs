//! Integer half-band decimation for high-rate PCM16 frames.
//!
//! Keep the motor, cue points, waveform analysis, and audio queue in
//! 44.1 or 48 kHz frames. For double and quadruple rates, low-pass
//! before discarding alternate frames. All C channels use the same
//! phase and ring position but accumulate independently. Retain state
//! across packets, including packets of odd length.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Ring indices are masked to five bits and the FIR sum fits i32."
)]

/// One 2:1 stage. The ring contains PCM16 samples before decimation.
#[derive(Clone, Copy, Debug)]
struct Half<const C: usize> {
    ring: [[i16; C]; 32],
    head: usize,
    first: bool,
    skip: bool,
}

impl<const C: usize> Half<C> {
    const fn new(skip: bool) -> Self {
        Self {
            ring: [[0; C]; 32],
            head: 0,
            first: true,
            skip,
        }
    }

    fn push(&mut self, x: [i16; C]) -> Option<[i16; C]> {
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
        let mut sum = self.ring[mid & 31].map(|x| i32::from(x) * 8192);
        for (i, weight) in SIDE.into_iter().enumerate() {
            let k = 2 * i + 1;
            let left = self.ring[(mid - k) & 31];
            let right = self.ring[(mid + k) & 31];
            for ch in 0..C {
                sum[ch] += (i32::from(left[ch]) + i32::from(right[ch])) * weight;
            }
        }

        // Negative lobes can overshoot either PCM rail.
        Some(sum.map(|x| {
            let y = ((x + 8192) >> 14).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
            i16::try_from(y).expect("clamped PCM16")
        }))
    }
}

/// A cascade of one or two stages, owned by a single reader.
#[derive(Clone, Copy, Debug)]
pub struct Decimator<const C: usize> {
    first: Half<C>,
    second: Half<C>,
}

impl<const C: usize> Decimator<C> {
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

    /// Push one PCM16 frame. Choose 4:1 for 176.4 or 192 kHz, or 2:1
    /// for 88.2 or 96 kHz. Use one ratio until the next reset.
    pub fn push(&mut self, sample: [i16; C], quarter: bool) -> Option<[i16; C]> {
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
                let sample = d.push([i16::MIN, i16::MAX], factor == 4);
                assert_eq!(sample, (i % factor == 0).then_some([i16::MIN, i16::MAX]));
                assert_eq!(sample, restored.push([i16::MIN, i16::MAX], factor == 4));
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
                if let Some(y) = d.push([x, 1301], quarter)
                    && i > 96
                {
                    assert_eq!(y, [0, 1301]);
                }
            }
        }
    }
}
