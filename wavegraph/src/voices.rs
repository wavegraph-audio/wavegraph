//! Bridge graph messages to the registered instrument's processor.
use crate::nodes::Message;
use alloc::rc::Rc;
use core::cell::RefCell;
use wavegraph_core::sample::I24;
use wavegraph_core::{Event, Port, Process, ProcessContext};
use wavegraph_instrument::{Instrument, InstrumentDefinition, Message as Input, Snapshot};

pub(crate) type ControlProbe = Rc<RefCell<InstrumentBuffer>>;

/// The renderer sizes the translation buffer alongside the track's event queue
/// before playback, including multiple clip events at the same tick.
pub(crate) struct InstrumentBuffer {
    pub(crate) events: Vec<Event<Input>>,
    pub(crate) snapshot: Snapshot,
}

pub(crate) struct Voice {
    inner: Box<dyn Instrument>,
    pub(crate) buffer: ControlProbe,
}

impl Voice {
    pub(crate) fn bind(
        definition: &InstrumentDefinition,
        options: &[(String, String)],
        rate: u32,
        sound: Option<&[u8]>,
    ) -> Result<Self, String> {
        let mut inner = definition.instantiate(rate, options)?;
        let Some((Port::Message, inputs)) = inner.inlets().split_first() else {
            return Err("instrument needs a message inlet at port zero".into());
        };
        if inputs.len() != definition.inputs.len()
            || !inputs.iter().all(|p| *p == Port::Signal)
            || inner.outlets().len() != definition.outputs.len()
            || !inner.outlets().iter().all(|p| *p == Port::Signal)
        {
            return Err("instrument signal ports differ from its definition".into());
        }
        if let Some(bytes) = sound {
            inner.restore(bytes)?;
        }
        // Prime the reusable state before the first render. A player without
        // an editor can still be inspected by a remote client at any point.
        let mut snapshot = Snapshot::default();
        inner.capture(&mut snapshot);
        Ok(Self {
            inner,
            buffer: Rc::new(RefCell::new(InstrumentBuffer {
                events: Vec::with_capacity(crate::engine::MAX_EVENTS),
                snapshot,
            })),
        })
    }
}

impl Process<Message, I24> for Voice {
    fn inlets(&self) -> &[Port] {
        self.inner.inlets()
    }
    fn outlets(&self) -> &[Port] {
        self.inner.outlets()
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        let mut buffer = self.buffer.borrow_mut();
        buffer.events.clear();
        for event in cx.events {
            let message = match event.message {
                Message::Midi(m) => Input::Midi(m),
                Message::Slide(n) => Input::Slide(n),
                Message::ClipControl(cc, v) => Input::ClipControl(cc, v),
                Message::EndClip => Input::EndClip,
                Message::Stop | Message::Start => Input::Reset,
                Message::Instrument(input) => input,
                Message::BassPreset(p, _) => Input::Preset(p as usize),
                Message::Pause | Message::Resume | Message::Tempo(_) | Message::Effect(_) => {
                    continue;
                }
            };
            buffer.events.push(Event {
                frame: event.frame,
                port: event.port,
                message,
            });
        }
        self.inner.process(&mut ProcessContext {
            frames: cx.frames,
            inputs: cx.inputs,
            outputs: cx.outputs,
            events: &buffer.events,
            emit: &mut Err,
        });
        self.inner.capture(&mut buffer.snapshot);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::rack::DRUM_GAIN_CCS;
    use wavegraph_909::{BassDrum, Samples, Tr909};
    use wavegraph_compiler::Node;
    use wavegraph_core::midi::MidiMessage;
    impl Voice {
        fn new(node: &Node, rate: u32) -> Result<Self, String> {
            Self::bind(
                crate::BUILTINS
                    .find(&node.kind)
                    .ok_or("unknown test instrument")?,
                &node.options,
                rate,
                None,
            )
        }
        fn value(&self, id: u16) -> f32 {
            self.buffer
                .borrow()
                .snapshot
                .value(id)
                .expect("observed instrument control")
        }
        fn apply(&mut self, message: Message) {
            let mut left = [];
            let mut right = [];
            let count = self.outlets().len();
            let mut outs: [&mut [I24]; 2] = [&mut left, &mut right];
            self.process(&mut ProcessContext {
                frames: 0,
                inputs: &[],
                outputs: &mut outs[..count],
                events: &[Event {
                    port: 0,
                    frame: 0,
                    message,
                }],
                emit: &mut Err,
            });
        }
    }
    use wavegraph_core::sample::FromSample;
    use wavegraph_core::{Event, midi::Note};
    #[test]
    fn recall_preserves_clip_automation_and_restores_the_new_preset() {
        use wavegraph_303::FactoryPreset;
        let mut voice = Voice::new(
            &Node {
                alias: "bass".into(),
                kind: "tb303".into(),
                options: vec![],
                line: 1,
            },
            44_100,
        )
        .expect("303");
        voice.apply(Message::ClipControl(74, 127));
        voice.apply(Message::ClipControl(18, 64));
        voice.apply(Message::BassPreset(FactoryPreset::DevilDrive, 0));

        assert_eq!(voice.value(74), 8000.);
        assert_eq!(voice.value(18), 1.);
        assert_eq!(
            voice.value(u16::from(wavegraph_303::Parameter::Overdrive.cc())),
            28. / 36.
        );
        voice.apply(Message::EndClip);

        assert_eq!(voice.value(74), 445.);
        assert_eq!(voice.value(18), 2.);
    }

    #[test]
    fn clip_automation_returns_to_the_patch_or_last_live_setting() {
        let mut voice = Voice::new(
            &Node {
                alias: "acid".into(),
                kind: "tb303".into(),
                options: vec![("cutoff".into(), "315".into())],
                line: 1,
            },
            44_100,
        )
        .expect("valid voice");
        let cutoff = |voice: &Voice| voice.value(74);
        voice.apply(Message::ClipControl(74, 127));
        assert_eq!(cutoff(&voice), 8000.);
        voice.apply(Message::EndClip);
        assert_eq!(cutoff(&voice), 315.);
        voice.apply(Message::ClipControl(74, 100));
        voice.apply(Message::Midi(MidiMessage::Control(74, 30)));
        let live = cutoff(&voice);
        voice.apply(Message::ClipControl(74, 110));
        assert_eq!(cutoff(&voice), live);
        voice.apply(Message::Stop);
        assert_eq!(cutoff(&voice), live);
        voice.apply(Message::ClipControl(74, 127));
        assert_eq!(cutoff(&voice), 8000.);
    }

    #[test]
    fn drum_gain_controllers_mute_and_restore_each_ringing_lane() {
        for (kind, pads) in [
            ("tr808", [36, 38, 42, 46, 39, 56]),
            ("tr909", [36, 38, 39, 42, 46, 51]),
        ] {
            let node = Node {
                alias: "kit".into(),
                kind: kind.into(),
                options: vec![],
                line: 1,
            };
            for (cc, number) in DRUM_GAIN_CCS.zip(pads) {
                let mut voice = Voice::new(&node, 44_100).expect("factory kit");
                voice.apply(Message::Midi(MidiMessage::On(Note {
                    number,
                    velocity: 110,
                })));
                for level in [64, 0, 127] {
                    voice.apply(Message::Midi(MidiMessage::Control(cc, level)));
                    let mut mix = [I24::default(); 128];
                    let mut key = mix;
                    voice.process(&mut ProcessContext {
                        frames: 128,
                        inputs: &[],
                        outputs: &mut [&mut mix, &mut key],
                        events: &[],
                        emit: &mut Err,
                    });
                    assert_eq!(
                        mix.iter().any(|s| s.inner() != 0),
                        level != 0,
                        "{kind} {number}"
                    );
                    assert_eq!(
                        key.iter().any(|s| s.inner() != 0),
                        level != 0 && number == 36
                    );
                }
            }
        }
    }

    #[test]
    fn each_instrument_starts_at_the_event_frame_and_the_kick_feeds_its_own_bus() {
        for kind in ["tb303", "tr808", "tr909"] {
            let node = Node {
                alias: "voice".into(),
                kind: kind.into(),
                options: vec![],
                line: 1,
            };
            let mut voice = Voice::new(&node, 44_100).expect("valid voice");
            let mut mix = [I24::default(); 128];
            let mut kick = [I24::default(); 128];
            let mut outputs: [&mut [I24]; 2] = [&mut mix, &mut kick];
            let count = voice.outlets().len();
            let note = Note {
                number: 36,
                velocity: 120,
            };
            voice.process(&mut ProcessContext {
                frames: 128,
                inputs: &[],
                outputs: &mut outputs[..count],
                events: &[Event {
                    frame: 31,
                    port: 0,
                    message: Message::Midi(MidiMessage::On(note)),
                }],
                emit: &mut Err,
            });
            assert!(mix[..31].iter().all(|v| v.inner() == 0), "{kind}");
            assert!(mix[31..].iter().any(|v| v.inner() != 0), "{kind}");
            if kind == "tr909" {
                let mut reference =
                    Tr909::with_decay(Samples::X0XPROC1, 44_100, 1, 55).expect("factory kit");
                assert_eq!(kick[..31], [I24::default(); 31]);
                reference.trigger(wavegraph_909::Voice::Kick);
                for (out, key) in mix[31..].iter().zip(&kick[31..]) {
                    let dry = reference.next_voices()[0];
                    assert_eq!(*key, I24::from_sample(dry));
                    assert_eq!(out.inner(), BassDrum::parallel_drive(dry) << 8);
                }
            } else if kind == "tr808" {
                assert_eq!(mix, kick, "only the kick was struck in {kind}");
            }
        }
    }
}
