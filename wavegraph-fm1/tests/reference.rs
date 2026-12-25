//! Compare one block of checked IR with the same graph after v1 encoding,
//! loading, linking, and rendering. Both paths call the same test processors
//! with separate state. Only the VM uses the bytecode and DSP backend.

use wavegraph_compiler::ir::{self, Kind, Schedule};
use wavegraph_core::{Event, Port, Process, ProcessContext, sample::I24};
use wavegraph_dsp::{
    bytecode::{Program, verify},
    dsp::Software,
};

#[path = "../src/instrument/budget.rs"]
mod budget;
#[path = "../assets/rack/ports.rs"]
mod ports;
#[path = "reference/wire.rs"]
mod wire;

const CODE: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/rack-full.wgb")),
    include_bytes!(concat!(env!("OUT_DIR"), "/rack-half.wgb")),
];
const TAPS: [[u8; 2]; 2] = include!(concat!(env!("OUT_DIR"), "/rack-outputs.rs"));
const FRAMES: usize = 4;
type Block = [I24; FRAMES];
type Trace = Vec<(usize, Event<i32>)>;

/// A counter makes a skipped or repeated call audible in the next block.
/// Distinct seeds and port weights distinguish cables with the same arity.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Probe {
    count: i32,
    inputs: Vec<Port>,
    outputs: Vec<Port>,
}

impl Process<i32, I24> for Probe {
    fn inlets(&self) -> &[Port] {
        &self.inputs
    }

    fn outlets(&self) -> &[Port] {
        &self.outputs
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, i32, I24>) {
        let mut pending = cx.events.iter().peekable();
        for frame in 0..cx.frames {
            // The last reset at this frame determines the sample, but the
            // feedback outlet reports every reset in delivery order.
            while let Some(event) = pending.next_if(|event| event.frame == frame) {
                self.count = event.message;
                (cx.emit)(Event {
                    port: cx.outputs.len(),
                    ..*event
                })
                .expect("collect feedback");
            }

            // Weight inputs by their one-based port numbers. A different
            // offset on each outlet also exposes swaps of stereo outputs.
            let mut word = self.count;
            for (input, weight) in cx.inputs.iter().zip(1_i32..) {
                word = word.saturating_add(input[frame].inner().saturating_mul(weight));
            }
            for (output, offset) in cx.outputs.iter_mut().zip(0_i32..) {
                output[frame] = I24::from_pcm_i32(word.saturating_add(offset));
            }
            self.count = self.count.saturating_add(1);
        }
    }
}

/// Give each result its own block and keep every intermediate observable.
/// Evaluate gain and mix in PCM counts, clipping at each operation.
fn reference(
    graph: &Schedule,
    nodes: &mut [Probe],
    events: &[&[Event<i32>]],
    trace: &mut Trace,
) -> Vec<Block> {
    let mut values: Vec<Block> = Vec::new();
    for op in graph.operations() {
        assert_eq!(values.len(), op.outputs.start);
        let mut results = vec![[I24::SILENCE; FRAMES]; op.outputs.len()];
        let inputs: Vec<_> = op
            .inputs
            .iter()
            .map(|id| values[id.index()].as_slice())
            .collect();
        match op.kind {
            Kind::Call(id) => {
                // Index state and events by declaration, even if a producer
                // declared later has to run before its consumer.
                let index = id.index();
                let mut outputs: Vec<_> = results.iter_mut().map(Block::as_mut_slice).collect();
                nodes[index].process(&mut ProcessContext {
                    frames: FRAMES,
                    inputs: &inputs,
                    outputs: &mut outputs,
                    events: events.get(index).copied().unwrap_or_default(),
                    emit: &mut |event| {
                        trace.push((index, event));
                        Ok(())
                    },
                });
            }
            Kind::Gain(level) => {
                // Level 128 is unity. Euclidean division rounds negative
                // fractions toward minus infinity, like Q23 gain on device.
                results[0] = core::array::from_fn(|t| {
                    let product = inputs[0][t].inner().saturating_mul(i32::from(level));
                    I24::from_pcm_i32(product.div_euclid(128))
                });
            }
            Kind::Mix => {
                results[0] = core::array::from_fn(|t| {
                    I24::from_pcm_i32(inputs[0][t].inner().saturating_add(inputs[1][t].inner()))
                });
            }
        }
        values.extend(results);
    }
    values
}

fn compare<const N: usize>(routes: [&Schedule; N], resets: &[&[Event<i32>]]) {
    let encoded = routes.map(|route| route.clone().into_compiled());
    let plans = encoded.each_ref().map(|image| {
        Program::<{ budget::OPS }, { budget::PORTS }>::load(&image.bytecode, &image.outputs)
            .expect("load v1 rack")
    });

    // Preserve both sets of counters across route changes. Only the first
    // block receives resets, so a fresh start on a later block is visible.
    let mut expected: Vec<_> = routes[0]
        .nodes()
        .iter()
        .zip(1_i32..)
        .map(|(node, count)| {
            let spec = ports::signal_ports(&node.kind).expect("rack object");
            let with_message = |n| {
                let mut ports = vec![Port::Signal; n];
                ports.push(Port::Message);
                ports
            };
            Probe {
                count,
                inputs: with_message(spec.inputs.len()),
                outputs: with_message(spec.outputs.len()),
            }
        })
        .collect();
    let mut actual = expected.clone();
    let mut table: Vec<_> = actual.iter_mut().collect();
    let mut patch = plans[0].bind_nodes(&mut table).expect("bind probe state");
    let mut buses = [[I24::MAX; FRAMES]; budget::BUS_COUNT];
    for (block, (graph, plan)) in routes.into_iter().zip(&plans).enumerate() {
        let usage = graph.resources();
        assert_eq!(plan.resources(), usage);
        let image = &encoded[block];
        assert_eq!(verify(&image.bytecode, &image.outputs), Ok(usage));
        if block != 0 {
            patch.replace(plan, buses.len()).expect("switch routes");
        }
        let events = if block == 0 { resets } else { &[] };
        let mut trace = Trace::new();
        let values = reference(graph, &mut expected, events, &mut trace);

        let mut emitted = Trace::new();
        // The device reserves one pool for both programs. A shorter
        // schedule must leave the spare planes from the last block alone.
        let before = buses;
        patch
            .render(&mut Software, &mut buses, events, |index, event| {
                emitted.push((usize::from(index), event));
                Ok(())
            })
            .expect("render v1");
        assert_eq!(emitted, trace);
        assert_eq!(buses[..plan.buses()], values);
        assert_eq!(buses[plan.buses()..], before[plan.buses()..]);
        assert_eq!(patch.taps().len(), graph.outputs().len());
        for (&tap, id) in patch.taps().iter().zip(graph.outputs()) {
            assert_eq!(usize::from(tap), id.index());
        }
    }
    assert_eq!(actual, expected);
}

fn reset(frame: usize, message: i32) -> Event<i32> {
    Event {
        frame,
        port: 0,
        message,
    }
}

#[test]
fn changing_the_fm1_master_gain_preserves_every_stem_and_counter() {
    let [full, half] = [
        include_str!("../assets/rack/full.wg"),
        include_str!("../assets/rack/half.wg"),
    ]
    .map(|tail| {
        let graph = include_str!("../assets/rack/graph.wg");
        ir::rack(&format!("{graph}\n{tail}"), ports::signal_ports).expect("FM-1 rack")
    });

    // Four main/aux pairs, six insert outputs, three mixer outputs,
    // two effect returns, and a stereo master total 21 values. Trimming
    // both sides adds two operations and two values without adding state.
    for (i, (graph, ops, values)) in [(&full, 9, 21), (&half, 11, 23)].into_iter().enumerate() {
        let r = graph.resources();
        assert_eq!(
            (r.objects, r.calls, r.operations, r.values),
            (9, 9, ops, values)
        );
        assert_eq!((r.max_inputs, r.max_outputs, r.taps), (8, 6, 2));

        // Check the actual artifacts as well as the in-memory encoding.
        // A change to fragment ordering or the output table must fail here.
        let image = graph.clone().into_compiled();
        assert_eq!(image.bytecode, CODE[i]);
        assert_eq!(image.outputs, TAPS[i]);
        assert_eq!(verify(CODE[i], &TAPS[i]), Ok(r));
    }

    // Channel one emits twice at frame two, then channel two emits at
    // frame zero. Sorting all feedback by frame would reverse the calls.
    compare(
        [&full, &half, &full],
        &[&[reset(2, 10), reset(2, -23)], &[reset(0, 5)]],
    );
}

#[test]
fn a_shared_source_clips_before_the_half_gain_rounds() {
    let graph = ir::rack(
        "node a channel
         mix twice a.out a.out
         gain trim twice.out 64
         gain dry a.out 64
         output left trim.out
         output right dry.out",
        ports::signal_ports,
    )
    .expect("fan out");
    // Both doubled samples exceed their respective rails. The dry branch
    // keeps the odd negative count that distinguishes floor from truncation.
    compare([&graph], &[&[reset(0, 5_000_000), reset(2, -5_000_001)]]);
}
