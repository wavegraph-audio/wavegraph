//! One-shot playback of borrowed PCM clips without allocation.
//!
//! A [`OneShot`] or [`StereoOneShot`] owns a cursor. Copies share the
//! recording and advance independently. A kit can mix their frames directly
//! and decide which strikes stop other voices. Graphs can also deliver
//! [`Message`] events to the players through [`Process`].
//!
//! ```
//! use wavegraph_voices::pcm::OneShot;
//!
//! let mut hat = OneShot::from_pcm16le(&[3, 0, 2, 0]).expect("two frames");
//! hat.trigger();
//! assert_eq!(hat.next_frame(), 3);
//! hat.stop();
//! assert_eq!(hat.next_frame(), 0);
//! ```

#[cfg(feature = "resample")]
mod resampled;
#[cfg(feature = "packed-pcm")]
mod rice;
mod stereo;

pub use stereo::StereoOneShot;
use wavegraph_core::{Port, Process, ProcessContext, sample::FromSample};

/// Frame-timed controls for a one-shot voice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    /// Start at the first sample, including when already playing.
    Trigger,
    /// Silence the voice from this frame onward.
    Stop,
}

/// Interpolate two PCM16 frames at a Q32 fractional source position.
/// Keep a wide result for pitched voices that apply envelope gain before narrowing.
#[must_use]
#[inline]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "A Q15 fraction times the PCM16 difference fits i32."
)]
pub fn interpolate_pcm16(first: i16, next: i16, phase: u32) -> i32 {
    // For position t = phase / 2^32, the interpolant is a + (b - a)t.
    // Use the high 15 fraction bits so |b - a| * fraction is at most
    // 65,535 * 32,767 and the signed product fits in i32. Shifting the
    // result back by 15 restores PCM units, rounding toward negative infinity.
    let a = i32::from(first);
    let b = i32::from(next);
    let fraction = (phase >> 17).cast_signed();
    a + (((b - a) * fraction) >> 15)
}

/// Split interleaved PCM16LE into complete channel frames without copying.
/// A zero channel count or an incomplete frame returns `None`.
#[must_use]
pub const fn pcm16le_frames<const CHANNELS: usize>(bytes: &[u8]) -> Option<&[[[u8; 2]; CHANNELS]]> {
    if CHANNELS == 0 {
        return None;
    }
    let (samples, partial_sample) = bytes.as_chunks::<2>();
    let (frames, partial_frame) = samples.as_chunks::<CHANNELS>();
    if partial_sample.is_empty() && partial_frame.is_empty() {
        Some(frames)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug)]
struct RawPcm<'a, const CHANNELS: usize> {
    frames: &'a [[[u8; 2]; CHANNELS]],
    remaining: &'a [[[u8; 2]; CHANNELS]],
}

impl<'a, const CHANNELS: usize> RawPcm<'a, CHANNELS> {
    const fn from_pcm16le(bytes: &'a [u8]) -> Option<Self> {
        match pcm16le_frames(bytes) {
            Some(frames) => Some(Self {
                frames,
                remaining: &[],
            }),
            None => None,
        }
    }

    fn trigger(&mut self) {
        self.remaining = self.frames;
    }

    fn stop(&mut self) {
        self.remaining = &[];
    }

    const fn is_active(&self) -> bool {
        !self.remaining.is_empty()
    }

    fn next_frame(&mut self) -> [i16; CHANNELS] {
        let Some((&frame, tail)) = self.remaining.split_first() else {
            return [0; CHANNELS];
        };
        self.remaining = tail;
        frame.map(i16::from_le_bytes)
    }

    fn mix_into<I: ExactSizeIterator>(
        &mut self,
        mut output: I,
        mut mix: impl FnMut(I::Item, [i16; CHANNELS]),
    ) {
        let (frames, tail) = self
            .remaining
            .split_at(self.remaining.len().min(output.len()));
        for (&frame, dst) in frames.iter().zip(&mut output) {
            mix(dst, frame.map(i16::from_le_bytes));
        }
        self.remaining = tail;
        for dst in output {
            mix(dst, [0; CHANNELS]);
        }
    }
}

/// One mono voice. Copies share the immutable clip and play independently.
#[derive(Clone, Copy, Debug)]
pub struct OneShot<'a>(Storage<'a>);

#[derive(Clone, Copy, Debug)]
enum Storage<'a> {
    Raw(RawPcm<'a, 1>),
    #[cfg(feature = "resample")]
    Resampled(resampled::Resampled<'a>),
    #[cfg(feature = "packed-pcm")]
    Packed {
        clip: fm1_assets::pcm::PackedPcm16<'a>,
        cursor: Option<fm1_assets::pcm::Samples<'a>>,
    },
    #[cfg(feature = "packed-pcm")]
    Rice(rice::Voice<'a>),
}

impl<'a> OneShot<'a> {
    /// Borrow raw signed 16-bit little-endian PCM at the playback sample rate.
    /// A new voice is silent until triggered. An empty clip is valid.
    /// Returns `None` if the last frame is missing a byte.
    #[must_use]
    pub const fn from_pcm16le(bytes: &'a [u8]) -> Option<Self> {
        match RawPcm::from_pcm16le(bytes) {
            Some(pcm) => Some(Self(Storage::Raw(pcm))),
            None => None,
        }
    }

    /// Play a raw one-shot at its original pitch and duration on another clock.
    /// Rates are in Hz. Zero rates and incomplete frames are rejected.
    #[cfg(feature = "resample")]
    #[must_use]
    pub fn from_pcm16le_at_rate(bytes: &'a [u8], source: u32, output: u32) -> Option<Self> {
        if source == output && source != 0 {
            return Self::from_pcm16le(bytes);
        }
        let pcm = RawPcm::from_pcm16le(bytes)?;
        resampled::Resampled::new(pcm, source, output).map(|pcm| Self(Storage::Resampled(pcm)))
    }

    /// Borrow a validated packed PCM16 clip. Triggering starts a new cursor.
    #[cfg(feature = "packed-pcm")]
    #[must_use]
    pub const fn from_packed(clip: fm1_assets::pcm::PackedPcm16<'a>) -> Self {
        Self(Storage::Packed { clip, cursor: None })
    }

    /// Borrow a WGR1 mono one-shot with Rice-coded prediction errors.
    /// This checks the header and stream bounds. A truncated or invalid
    /// code during playback stops the voice. Each trigger resets the
    /// predictor, including when the previous hit is still playing.
    #[cfg(feature = "packed-pcm")]
    #[must_use]
    pub const fn from_rice(bytes: &'a [u8]) -> Option<Self> {
        match rice::Voice::new(bytes) {
            Some(voice) => Some(Self(Storage::Rice(voice))),
            None => None,
        }
    }

    /// Play from the beginning on the next frame.
    pub fn trigger(&mut self) {
        match &mut self.0 {
            Storage::Raw(pcm) => pcm.trigger(),
            #[cfg(feature = "resample")]
            Storage::Resampled(pcm) => pcm.trigger(),
            #[cfg(feature = "packed-pcm")]
            Storage::Packed { clip, cursor } => *cursor = Some(clip.samples()),
            #[cfg(feature = "packed-pcm")]
            Storage::Rice(voice) => voice.trigger(),
        }
    }

    /// Silence this voice immediately.
    pub fn stop(&mut self) {
        match &mut self.0 {
            Storage::Raw(pcm) => pcm.stop(),
            #[cfg(feature = "resample")]
            Storage::Resampled(pcm) => pcm.stop(),
            #[cfg(feature = "packed-pcm")]
            Storage::Packed { cursor, .. } => *cursor = None,
            #[cfg(feature = "packed-pcm")]
            Storage::Rice(voice) => voice.stop(),
        }
    }

    /// Whether this one-shot still has frames to play.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        match &self.0 {
            Storage::Raw(pcm) => pcm.is_active(),
            #[cfg(feature = "resample")]
            Storage::Resampled(pcm) => pcm.is_active(),
            #[cfg(feature = "packed-pcm")]
            Storage::Packed { cursor, .. } => matches!(cursor, Some(c) if c.remaining() != 0),
            #[cfg(feature = "packed-pcm")]
            Storage::Rice(voice) => voice.is_active(),
        }
    }

    /// Read one mono frame for a containing instrument. An idle voice yields zero.
    pub fn next_frame(&mut self) -> i16 {
        match &mut self.0 {
            Storage::Raw(pcm) => pcm.next_frame()[0],
            #[cfg(feature = "resample")]
            Storage::Resampled(pcm) => pcm.next_frame(),
            #[cfg(feature = "packed-pcm")]
            Storage::Packed { cursor, .. } => cursor.as_mut().and_then(Iterator::next).unwrap_or(0),
            #[cfg(feature = "packed-pcm")]
            Storage::Rice(voice) => voice.next_frame(),
        }
    }

    /// Mix the next PCM sample into each destination frame. Frames beyond
    /// the end of the clip receive a zero sample.
    pub fn mix_into<I: ExactSizeIterator>(&mut self, output: I, mut mix: impl FnMut(I::Item, i16)) {
        match &mut self.0 {
            Storage::Raw(pcm) => pcm.mix_into(output, |dst, [sample]| mix(dst, sample)),
            #[cfg(feature = "resample")]
            Storage::Resampled(pcm) => {
                for dst in output {
                    mix(dst, pcm.next_frame());
                }
            }
            #[cfg(feature = "packed-pcm")]
            Storage::Packed { cursor, .. } => {
                let mut output = output;
                if let Some(samples) = cursor {
                    for (pcm, dst) in samples.take(output.len()).zip(&mut output) {
                        mix(dst, pcm);
                    }
                }
                for dst in output {
                    mix(dst, 0);
                }
            }
            #[cfg(feature = "packed-pcm")]
            Storage::Rice(voice) => {
                for dst in output {
                    mix(dst, voice.next_frame());
                }
            }
        }
    }

    fn render<S: FromSample<i16>>(&mut self, output: &mut [S]) {
        self.mix_into(output.iter_mut(), |out, sample| {
            *out = S::from_sample(sample)
        });
    }
}

impl<S: FromSample<i16>> Process<Message, S> for OneShot<'_> {
    fn try_reset(&mut self) -> bool {
        self.stop();
        true
    }

    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, S>) {
        let output = &mut cx.outputs[0];
        let mut start = 0;
        for event in cx.events {
            self.render(&mut output[start..event.frame]);
            match event.message {
                Message::Trigger => self.trigger(),
                Message::Stop => self.stop(),
            }
            start = event.frame;
        }
        self.render(&mut output[start..]);
    }
}

#[cfg(test)]
mod tests {
    use super::{OneShot, interpolate_pcm16, pcm16le_frames};

    #[test]
    fn frames_require_whole_samples_and_complete_channels() {
        assert_eq!(pcm16le_frames::<0>(&[]), None);
        assert_eq!(pcm16le_frames::<1>(&[1]), None);
        assert_eq!(pcm16le_frames::<2>(&[1, 2]), None);
        assert_eq!(
            pcm16le_frames::<2>(&[1, 2, 3, 4]),
            Some(&[[[1, 2], [3, 4]]][..])
        );
    }

    #[test]
    fn interpolation_rounds_down_in_both_directions() {
        let half = 1 << 31;
        assert_eq!(interpolate_pcm16(i16::MIN, i16::MAX, half), -1);
        assert_eq!(interpolate_pcm16(i16::MAX, i16::MIN, half), -1);
    }

    #[test]
    fn copies_borrow_the_same_clip_but_have_independent_cursors() {
        let mut first = OneShot::from_pcm16le(&[3, 0, 2, 0]).expect("complete frames");
        first.trigger();
        let mut second = first;
        assert_eq!(first.next_frame(), 3);
        second.stop();
        assert_eq!(second.next_frame(), 0);
        assert_eq!(first.next_frame(), 2);
    }
}
