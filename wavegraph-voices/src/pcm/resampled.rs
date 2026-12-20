//! Interpolated, rate-correct playback of an unpitched one-shot.

use super::RawPcm;

#[derive(Clone, Copy, Debug)]
pub(super) struct Resampled<'a> {
    pcm: RawPcm<'a, 1>,
    whole: usize,
    subframe: u32,
    phase: u32,
}

impl<'a> Resampled<'a> {
    pub(super) fn new(pcm: RawPcm<'a, 1>, source: u32, output: u32) -> Option<Self> {
        if source == 0 || output == 0 {
            return None;
        }
        // Q32 source frames per output frame, rounded up to retire a sample
        // on time when a rational clock lands exactly on its endpoint.
        let step = (u64::from(source) << 32).div_ceil(u64::from(output));
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Low word is the fractional part."
        )]
        let subframe = step as u32;
        Some(Self {
            pcm,
            whole: usize::try_from(step >> 32).ok()?,
            subframe,
            phase: 0,
        })
    }

    pub(super) fn trigger(&mut self) {
        self.pcm.trigger();
        self.phase = 0;
    }

    pub(super) fn stop(&mut self) {
        self.pcm.stop();
    }

    pub(super) const fn is_active(&self) -> bool {
        self.pcm.is_active()
    }

    pub(super) fn next_frame(&mut self) -> i16 {
        let Some(([bytes], tail)) = self.pcm.remaining.split_first() else {
            return 0;
        };
        let first = i16::from_le_bytes(*bytes);
        let next = tail.first().map_or(0, |[bytes]| i16::from_le_bytes(*bytes));
        let sample = super::interpolate_pcm16(first, next, self.phase);
        let (phase, carry) = self.phase.overflowing_add(self.subframe);
        self.phase = phase;
        let skip = self.whole.saturating_add(usize::from(carry));
        self.pcm.remaining = self.pcm.remaining.get(skip..).unwrap_or_default();
        i16::try_from(sample).expect("linear interpolation within PCM16")
    }
}
