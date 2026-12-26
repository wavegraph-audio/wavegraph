//! Channel and master gain, with post-channel, pre-crossfader stereo VU taps.

use super::{FRAMES, I24};
use core::sync::atomic::{AtomicU32, Ordering};

pub(crate) const UNITY: u8 = 128;

pub(super) struct Gain {
    current: u8,
    pub(super) target: u8,
}

impl Default for Gain {
    fn default() -> Self {
        Self {
            current: UNITY,
            target: UNITY,
        }
    }
}

impl Gain {
    pub(super) fn unity(&self) -> bool {
        self.current == UNITY && self.target == UNITY
    }

    pub(super) fn next(&mut self) -> i32 {
        // Slew by one detent per sample (at most 2.9 ms), linked in stereo.
        if self.current < self.target {
            self.current = self.current.saturating_add(1);
        } else if self.current > self.target {
            self.current = self.current.saturating_sub(1);
        }
        i32::from(self.current)
    }
}

#[derive(Default)]
pub(super) struct Channel {
    pub(super) gain: Gain,
    envelope: [u32; 2],
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Q23 × Q7 and a full block of rectified Q23 fit their accumulators."
)]
impl Channel {
    pub(super) fn mix(&mut self, outputs: &mut [&mut [I24]], frames: usize, fade: i32) {
        let [left, right] = outputs else {
            unreachable!("stereo bus")
        };
        if !self.gain.unity() {
            for (l, r) in left.iter_mut().zip(&mut **right) {
                let gain = self.gain.next();
                *l = l.attenuate(gain);
                *r = r.attenuate(gain);
            }
        }
        for (samples, envelope) in [left, right].into_iter().zip(&mut self.envelope) {
            let signal = &mut samples[..frames];
            let sum: u32 = signal.iter().map(|s| s.inner().unsigned_abs()).sum();
            let mean = sum / u32::try_from(FRAMES).expect("audio block size");
            // Rectified-average VU ballistics. At 44.1 kHz, 24 blocks per time
            // constant reaches 99% of a sustained amplitude in about 310 ms.
            *envelope = (23 * *envelope + mean) / 24;
            if fade != i32::from(UNITY) {
                for sample in signal {
                    *sample = sample.attenuate(fade);
                }
            }
        }
    }

    pub(super) fn publish(&self, meter: &AtomicU32, tail: bool) {
        let [left, right] = self.envelope.map(|v| (v >> 8).min(0x7fff));
        meter.store(
            left | right << 15 | u32::from(tail) << 30,
            Ordering::Relaxed,
        );
    }
}

pub(super) fn read(meter: &AtomicU32) -> ([u16; 2], bool) {
    let raw = meter.load(Ordering::Relaxed);
    let levels = [raw, raw >> 15].map(|v| u16::try_from(v & 0x7fff).expect("15-bit meter"));
    (levels, raw >> 30 != 0 || levels != [0; 2])
}
