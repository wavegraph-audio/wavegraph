//! Runtime block sizes use the same interpreter as fixed-size render buffers.
use core::cell::Cell;
use wavegraph_dsp::{
    Event, Port, Process, ProcessContext,
    bytecode::{Error, Program},
    dsp::Software,
};
use wavegraph_voices::{SubtractiveMessage as Message, SubtractiveVoice, Tuning, Waveform};

#[test]
fn varying_callback_sizes_match_a_fixed_block() {
    let program = Program::<3>::decode(&[
        1, 1, 0, 0, 1, // voice -> bus 0
        2, 0, 64, // half gain -> bus 1
        3, 0, 1, // mix -> bus 2
    ])
    .expect("graph");
    let tuning = Tuning::new(1760, 1).expect("clock");
    let mut fixed_voice = SubtractiveVoice::new(&tuning);
    let mut sliced_voice = SubtractiveVoice::new(&tuning);
    let mut fixed_objects: [&mut dyn Process<Message, f32>; 1] = [&mut fixed_voice];
    let mut sliced_objects: [&mut dyn Process<Message, f32>; 1] = [&mut sliced_voice];
    let mut fixed_patch = program.bind(&mut fixed_objects).expect("fixed voice");
    let mut sliced_patch = program.bind(&mut sliced_objects).expect("sliced voice");
    let notes = [
        Event {
            frame: 2,
            port: 0,
            message: Message::Waveform(Waveform::Sawtooth),
        },
        Event {
            frame: 2,
            port: 0,
            message: Message::NoteOn {
                note: 69,
                velocity: 64,
            },
        },
    ];
    let mut fixed = [[0.0; 8]; 3];
    let mut sliced = [[0.0; 8]; 3];
    fixed_patch
        .render(&mut Software, &mut fixed, &[&notes], |_, e| Err(e))
        .expect("eight frames");
    sliced_patch
        .render_slices(
            &mut Software,
            &mut sliced.each_mut().map(|bus| &mut bus[..3]),
            3,
            &[&notes],
            |_, e| Err(e),
        )
        .expect("first three frames");
    sliced_patch
        .render_slices(
            &mut Software,
            &mut sliced.each_mut().map(|bus| &mut bus[3..]),
            5,
            &[],
            |_, e| Err(e),
        )
        .expect("remaining five frames");
    assert_eq!(sliced, fixed);
    assert!(sliced[2].iter().any(|&sample| sample != 0.0));
}

struct Recorder<'a> {
    calls: &'a Cell<usize>,
    frames: &'a Cell<usize>,
    level: &'a Cell<f32>,
    signal: bool,
}

impl Process<f32> for Recorder<'_> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }

    fn outlets(&self) -> &[Port] {
        if self.signal { &[Port::Signal] } else { &[] }
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, f32>) {
        self.calls.set(self.calls.get().saturating_add(1));
        self.frames.set(cx.frames);
        for event in cx.events {
            self.level.set(event.message);
        }
        for output in cx.outputs.iter_mut() {
            output.fill(self.level.get());
        }
    }
}

#[test]
fn invalid_lengths_and_events_leave_outputs_and_objects_untouched() {
    let calls = Cell::new(0);
    let frames = Cell::new(0);
    let level = Cell::new(0.25);
    let mut source = Recorder {
        calls: &calls,
        frames: &frames,
        level: &level,
        signal: true,
    };
    let mut objects: [&mut dyn Process<f32>; 1] = [&mut source];
    let program = Program::<2>::decode(&[1, 1, 0, 0, 1, 2, 0, 64]).expect("graph");
    let mut patch = program.bind(&mut objects).expect("source");
    let mut first = [9.0; 4];
    let mut second = [9.0; 4];
    let change = Event {
        frame: 0,
        port: 0,
        message: 0.5,
    };
    assert_eq!(
        patch.render_slices(
            &mut Software,
            &mut [&mut first, &mut second[..3]],
            4,
            &[&[change]],
            |_, e| Err(e),
        ),
        Err(Error::Buffers)
    );
    assert_eq!(
        patch.render_slices(&mut Software, &mut [&mut first], 4, &[], |_, e| Err(e)),
        Err(Error::Buffers)
    );
    assert_eq!(
        patch.render_slices(
            &mut Software,
            &mut [&mut first, &mut second],
            4,
            &[&[Event { frame: 4, ..change }]],
            |_, e| Err(e),
        ),
        Err(Error::Event)
    );
    assert_eq!(calls.get(), 0);
    assert_eq!(level.get(), 0.25);
    assert_eq!(first, [9.0; 4]);
    assert_eq!(second, [9.0; 4]);

    // An unused buffer need not have the active block's length.
    let mut extra = [7.0];
    patch
        .render_slices(
            &mut Software,
            &mut [&mut first, &mut second, &mut extra],
            4,
            &[&[change]],
            |_, e| Err(e),
        )
        .expect("valid block");
    assert_eq!(calls.get(), 1);
    assert_eq!(frames.get(), 4);
    assert_eq!(first, [0.5; 4]);
    assert_eq!(second, [0.25; 4]);
    assert_eq!(extra, [7.0]);
}

#[test]
fn zero_frames_and_programs_without_signal_buses_deliver_events() {
    for signal in [false, true] {
        let calls = Cell::new(0);
        let frames = Cell::new(99);
        let level = Cell::new(0.0);
        let mut source = Recorder {
            calls: &calls,
            frames: &frames,
            level: &level,
            signal,
        };
        let code = [1, 1, 0, 0, u8::from(signal)];
        let program = Program::<1>::decode(&code).expect("control graph");
        let mut objects: [&mut dyn Process<f32>; 1] = [&mut source];
        let mut patch = program.bind(&mut objects).expect("recorder");
        let mut buffers: [&mut [f32]; 1] = [&mut []];
        let change = Event {
            frame: 0,
            port: 0,
            message: 0.75,
        };
        patch
            .render_slices(
                &mut Software,
                &mut buffers[..usize::from(signal)],
                0,
                &[&[change]],
                |_, e| Err(e),
            )
            .expect("zero-frame event");
        assert_eq!(calls.get(), 1);
        assert_eq!(frames.get(), 0);
        assert_eq!(level.get(), 0.75);
        assert_eq!(
            patch.render_slices(
                &mut Software,
                &mut buffers[..usize::from(signal)],
                0,
                &[&[Event { frame: 1, ..change }]],
                |_, e| Err(e),
            ),
            Err(Error::Event)
        );
        assert_eq!(calls.get(), 1);
        if !signal {
            patch
                .render_slices(
                    &mut Software,
                    &mut [],
                    7,
                    &[&[Event { frame: 6, ..change }]],
                    |_, e| Err(e),
                )
                .expect("control-only block");
            assert_eq!(frames.get(), 7);
        }
    }
}
