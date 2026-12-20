//! Stereo playback of a progressively decoded recording on a WGL media node.
use crate::nodes::Message;
use alloc::{rc::Rc, sync::Arc};
use core::{cell::Cell, ops::Range};
use wavegraph_audio::FRAMES;
use wavegraph_core::sample::I24;
use wavegraph_core::{Port, Process, ProcessContext};
use wavegraph_media::{FRAME_BYTES, Load};
use wavegraph_sampler::StereoSampler;

#[derive(Debug)]
pub(crate) struct Recording(pub Arc<Load>);

impl PartialEq for Recording {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

// The renderer and its media node run on the same DSP thread. Source changes
// take effect at the block boundary in the same queue order as transport events.
pub(crate) type Selection = Rc<Cell<Option<Recording>>>;

/// The input service supplies exactly one return block for each render it requests.
#[cfg(feature = "hardware")]
pub(crate) type Return = Rc<Cell<Option<wavegraph_audio::Block>>>;

#[cfg(feature = "hardware")]
#[derive(Default)]
pub(crate) struct External(pub Return);

#[cfg(feature = "hardware")]
impl Process<Message, I24> for External {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal; 2]
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        let samples = self.0.take().unwrap_or([[0; 2]; FRAMES]);
        for (channel, out) in cx.outputs.iter_mut().enumerate() {
            for (dest, frame) in out[..cx.frames].iter_mut().zip(&samples) {
                *dest = I24::from_pcm_i32(frame[channel]);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Player {
    pub selection: Selection,
    recording: Option<Recording>,
    position: usize,
    playing: bool,
}

impl Player {
    fn render(&mut self, outputs: &mut [&mut [I24]], range: Range<usize>) {
        if range.is_empty() || !self.playing {
            return;
        }
        let Some(recording) = &self.recording else {
            return;
        };
        let mut scratch = [0; FRAMES * FRAME_BYTES];
        let pcm = recording.0.clip().read_frames(
            self.position,
            &mut scratch[..range.len().saturating_mul(FRAME_BYTES)],
        );
        let (left, right) = outputs.split_at_mut(1);
        let mut sampler = StereoSampler::from_pcm16le(pcm).expect("complete stereo PCM frames");
        sampler.trigger();
        sampler.process(&mut ProcessContext {
            frames: range.len(),
            inputs: &[],
            outputs: &mut [&mut left[0][range.clone()], &mut right[0][range]],
            events: &[],
            emit: &mut Err,
        });
        self.position = self.position.saturating_add(pcm.len() / FRAME_BYTES);
        let extent = recording.0.clip().extent();
        if extent.complete && self.position >= extent.frames {
            self.playing = false;
        }
    }
}

impl Process<Message, I24> for Player {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal; 2]
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        if let Some(source) = self.selection.take() {
            self.recording = Some(source);
        }
        for output in &mut *cx.outputs {
            output[..cx.frames].fill(I24::default());
        }
        let mut start = 0;
        for event in cx.events {
            self.render(cx.outputs, start..event.frame);
            match event.message {
                Message::Start => {
                    self.position = 0;
                    self.playing = true;
                }
                Message::Stop => {
                    self.position = 0;
                    self.playing = false;
                }
                Message::Pause => self.playing = false,
                Message::Resume => self.playing = true,
                _ => {}
            }
            start = event.frame;
        }
        self.render(cx.outputs, start..cx.frames);
    }
}
