//! Play the generated Rust through the real signal program, and compare
//! both buses with an independent performance on SubtractiveVoice.

use super::{Hz, MONO, Millis, Note, SOURCE, bindings, voice};
use wavegraph_compiler::compile_source;
use wavegraph_core::{Dsp, Event, Port, Process, ProcessContext, sample::I24};
use wavegraph_dsp::{bytecode::Program, dsp::Software};
use wavegraph_voices::{
    Adsr, FilterEnvelopeSource, SubtractiveMessage as Message, SubtractiveVoice, Tuning, Waveform,
    render_mono_events,
};

mod generated {
    use super::{Hz, Millis, Note, SubtractiveVoice, voice};

    include!("dispatch.rs");
}

#[test]
fn generated_calls_are_current_and_controls_cost_no_signal_buses() {
    let (patch, code) = bindings(SOURCE).expect("typed patch");
    assert_eq!(code, include_str!("dispatch.rs"));
    let plain = compile_source(
        "patch Lead
            node voice Subtractive
            gain trim voice.out 96
            outlet dry voice.out
            outlet audio trim.out
        end",
        "Lead",
        |kind| (kind == "Subtractive").then_some(MONO),
    )
    .expect("signal-only patch");
    assert_eq!(patch.signals.bytecode, plain.bytecode);
    assert_eq!(patch.signals.outputs, plain.outputs);
}

#[test]
fn equal_width_is_not_a_unit_conversion() {
    let bad = SOURCE.replace("cutoff.out voice.cutoff", "decay.out voice.cutoff");
    let error = bindings(&bad).expect_err("milliseconds wired to frequency");
    assert_eq!(
        bad.lines()
            .nth(error.line.saturating_sub(1))
            .expect("line")
            .trim(),
        "connect decay.out voice.cutoff"
    );
    assert!(error.message.contains("Hz, found "));
    assert!(error.message.ends_with("Millis"));
}

// This test host needs a single stream of frame-timed gestures. The
// generated methods themselves take just the concrete inlet argument.
#[derive(Clone, Copy)]
enum Gesture {
    On(Note),
    Off(u8),
    Cutoff(Hz),
    Decay(Millis),
}

struct Lead<'a>(SubtractiveVoice<'a>);

impl Process<Gesture, I24> for Lead<'_> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Gesture, I24>) {
        render_mono_events(
            &mut self.0,
            cx,
            |voice, gesture| match gesture {
                Gesture::On(note) => generated::route_on(voice, note),
                Gesture::Off(key) => generated::route_off(voice, key),
                Gesture::Cutoff(hz) => generated::route_cutoff(voice, hz),
                Gesture::Decay(ms) => generated::route_decay(voice, ms),
            },
            |voice, out| assert!(voice.render_if_active(out)),
        );
    }
}

fn at<M>(frame: usize, message: M) -> Event<M> {
    Event {
        frame,
        port: 0,
        message,
    }
}

#[test]
fn q23_matches_handwritten_dispatch_at_and_between_block_boundaries() {
    let (patch, _) = bindings(SOURCE).expect("typed patch");
    let program = Program::<2>::decode(&patch.signals.bytecode).expect("CALL, GAIN");
    let tuning = Tuning::new(44_100, 1).expect("audio clock");
    let mut hand = SubtractiveVoice::new(&tuning);
    hand.apply(Message::Waveform(Waveform::Sawtooth));
    hand.apply(Message::FilterEnvelopeSource(FilterEnvelopeSource::Filter));
    hand.apply(Message::FilterEnvelopeDepth(18));
    let mut lead = Lead(hand.clone());
    let mut nodes = [&mut lead];
    let mut graph = program.bind_nodes(&mut nodes).expect("bind voice");

    // Send native messages directly on the reference path. In particular,
    // this path uses neither the generated fan-out nor the pluck conversion.
    let mut compare = |inputs: &[Event<Gesture>], expected: &[Event<Message>]| {
        let mut actual = [[I24::SILENCE; 128]; 2];
        graph
            .render(&mut Software, &mut actual, &[inputs], |_, e| Err(e))
            .expect("render");
        let mut dry = [I24::SILENCE; 128];
        hand.process(&mut ProcessContext {
            frames: dry.len(),
            inputs: &[],
            outputs: &mut [&mut dry],
            events: expected,
            emit: &mut Err,
        });
        let mut audio = [I24::SILENCE; 128];
        Software.gain(&dry, 96, &mut audio);
        assert_eq!(actual, [dry, audio]);
        audio
    };

    let strike = |number, velocity| Gesture::On(Note { number, velocity });
    let note_on = |note, velocity| Message::NoteOn { note, velocity };
    let contour = Adsr {
        attack_us: 1500,
        decay_us: 9000,
        sustain_percent: 35,
        release_us: 20_000,
    };
    let first = compare(
        &[
            at(0, Gesture::Cutoff(Hz(350))),
            at(0, Gesture::Decay(Millis(9))),
            at(31, strike(52, 109)),
            at(89, Gesture::Cutoff(Hz(1700))),
        ],
        &[
            at(0, Message::CutoffHz(350)),
            at(0, Message::VcaEnvelope(contour)),
            at(0, Message::FilterEnvelope(contour)),
            at(31, note_on(52, 109)),
            at(89, Message::CutoffHz(1700)),
        ],
    );
    assert!(first[..31].iter().all(|&sample| sample == I24::SILENCE));
    assert!(first[31..].iter().any(|&sample| sample != I24::SILENCE));

    // Retime a sounding voice at the boundary. A stale release must leave
    // the new pitch playing. The final on/off pair makes tie order audible.
    let edit = Adsr {
        decay_us: 4000,
        ..contour
    };
    compare(
        &[
            at(0, Gesture::Decay(Millis(4))),
            at(22, strike(64, 127)),
            at(22, Gesture::Off(52)),
            at(127, strike(67, 95)),
            at(127, Gesture::Off(67)),
        ],
        &[
            at(0, Message::VcaEnvelope(edit)),
            at(0, Message::FilterEnvelope(edit)),
            at(22, note_on(64, 127)),
            at(22, Message::NoteOff(52)),
            at(127, note_on(67, 95)),
            at(127, Message::NoteOff(67)),
        ],
    );
    for _ in 0..7 {
        compare(&[], &[]);
    }
    assert_eq!(compare(&[], &[]), [I24::SILENCE; 128]);
}
