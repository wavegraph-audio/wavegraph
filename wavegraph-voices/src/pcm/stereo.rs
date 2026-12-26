use super::{Message, RawPcm};
use wavegraph_core::{Port, Process, ProcessContext, sample::FromSample};

/// One stereo PCM voice with left and right signal outlets and a single playhead.
#[derive(Clone, Copy, Debug)]
pub struct StereoOneShot<'a>(RawPcm<'a, 2>);

impl<'a> StereoOneShot<'a> {
    /// Borrow interleaved signed PCM16LE at the output rate, left sample first.
    /// An empty clip is valid. An incomplete four-byte frame returns `None`.
    /// The voice starts silent until triggered.
    #[must_use]
    pub const fn from_pcm16le(bytes: &'a [u8]) -> Option<Self> {
        match RawPcm::from_pcm16le(bytes) {
            Some(pcm) => Some(Self(pcm)),
            None => None,
        }
    }

    /// Restart both channels on the next frame.
    pub fn trigger(&mut self) {
        self.0.trigger();
    }

    /// Silence both channels immediately.
    pub fn stop(&mut self) {
        self.0.stop();
    }

    /// Whether the voice still has stereo frames to play.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.0.is_active()
    }

    /// Read the next left and right samples. An idle voice yields two zeros.
    pub fn next_frame(&mut self) -> [i16; 2] {
        self.0.next_frame()
    }

    fn render<S: FromSample<i16>>(&mut self, left: &mut [S], right: &mut [S]) {
        self.0
            .mix_into(left.iter_mut().zip(right), |(left, right), [l, r]| {
                *left = S::from_sample(l);
                *right = S::from_sample(r);
            });
    }
}

impl<S: FromSample<i16>> Process<Message, S> for StereoOneShot<'_> {
    fn try_reset(&mut self) -> bool {
        self.stop();
        true
    }

    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal, Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, S>) {
        let [left, right] = cx
            .outputs
            .first_chunk_mut::<2>()
            .expect("two signal outlets");
        let mut start = 0;
        for event in cx.events {
            self.render(
                &mut left[start..event.frame],
                &mut right[start..event.frame],
            );
            match event.message {
                Message::Trigger => self.trigger(),
                Message::Stop => self.stop(),
            }
            start = event.frame;
        }
        self.render(&mut left[start..], &mut right[start..]);
    }
}
