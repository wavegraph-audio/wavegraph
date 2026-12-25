//! Check the graph independently of the v1 encoder and generated Rust.

use core::fmt::Write;
use std::sync::LazyLock;
use wavegraph_compiler::{
    NodeSpec,
    ir::{self, Kind},
};
use wavegraph_core::bytecode::{Op, VERSION};

#[test]
fn declaration_order_execution_order_and_exports_are_independent() {
    // The filter owns object zero. Object one produces both the right
    // channel feeding the filter and the left channel mixed in at half level.
    let source = "patch Voice
        node filter Low
        node pair Source
        connect pair.right filter.audio
        gain key pair.left 64
        mix sum key.out filter.out
        outlet mix sum.out
        outlet dry pair.right
        outlet tap pair.right
        end";
    let schedule = ir::source(source, "Voice", |kind| match kind {
        "Source" => Some(NodeSpec {
            inputs: &[],
            outputs: &["left", "right"],
        }),
        "Low" => Some(NodeSpec {
            inputs: &["audio"],
            outputs: &["out"],
        }),
        _ => None,
    })
    .expect("two-output source");

    let [pair, filter, gain, sum] =
        <&[_; 4]>::try_from(schedule.operations()).expect("four operations");
    assert!(matches!(pair.kind, Kind::Call(id) if id.index() == 1));
    assert!(matches!(filter.kind, Kind::Call(id) if id.index() == 0));
    assert_eq!(pair.outputs, 0..2);
    assert_eq!(filter.inputs[0].index(), 1);
    assert_eq!(gain.kind, Kind::Gain(64));
    assert_eq!(sum.kind, Kind::Mix);
    assert_eq!((gain.line, sum.line), (5, 6));
    assert_eq!(sum.inputs[0].index(), 3);
    assert_eq!(sum.inputs[1].index(), 2);
    assert_eq!(schedule.outputs()[1].1, schedule.outputs()[2].1);
    assert_eq!(schedule.value_count(), 5);

    // Repeated exports need no new samples. The built-in mix has two
    // inputs, but only the filter needs a native input slice.
    let usage = schedule.resources();
    assert_eq!((usage.objects, usage.calls, usage.operations), (2, 2, 4));
    assert_eq!((usage.values, usage.taps), (5, 3));
    assert_eq!((usage.max_inputs, usage.max_outputs), (1, 2));

    // Pin actual v1 bytes, including the argument order on the mix. A
    // matching mistake in an encoder and decoder must not hide a change.
    let program = schedule.into_compiled();
    let taps: Vec<_> = program.outputs.iter().map(|&(_, bus)| bus).collect();
    assert_eq!(wavegraph_vm::verify(&program.bytecode, &taps), Ok(usage));
    assert_eq!(
        program.outputs,
        [("mix".into(), 4), ("dry".into(), 1), ("tap".into(), 1)]
    );
    assert_eq!(
        program.bytecode,
        [
            1, // version
            1, 1, 0, 2, // pair
            1, 0, 1, 1, 1, // filter
            2, 0, 64, // gain
            3, 3, 2, // mix
        ]
    );
}

#[test]
fn a_full_value_table_can_still_feed_a_sink_with_255_inputs() {
    // A catalog can declare 255 distinct ports. One more source fills
    // the last addressable value, then the sink consumes values 1..=255.
    static NAMES: LazyLock<[String; 255]> =
        LazyLock::new(|| core::array::from_fn(|i| format!("p{i}")));
    static PORTS: LazyLock<[&str; 255]> =
        LazyLock::new(|| core::array::from_fn(|i| NAMES[i].as_str()));
    let ports = &PORTS[..];
    let mut text = String::from("node a Source\nnode b Bank\nnode c Sink\n");
    for port in ports {
        writeln!(text, "connect b.{port} c.{port}").expect("write cable");
    }
    text.push_str("output left a.out\noutput right b.p254");
    let schedule = ir::rack(&text, |kind| match kind {
        "Source" => Some(NodeSpec {
            inputs: &[],
            outputs: &["out"],
        }),
        "Bank" => Some(NodeSpec {
            inputs: &[],
            outputs: ports,
        }),
        "Sink" => Some(NodeSpec {
            inputs: ports,
            outputs: &[],
        }),
        _ => None,
    })
    .expect("maximum arity");
    assert_eq!(schedule.value_count(), 256);
    assert_eq!(schedule.operations()[2].outputs, 256..256);
    assert_eq!(schedule.outputs().map(|id| id.index()), [0, 255]);

    let usage = schedule.resources();
    assert_eq!((usage.max_inputs, usage.max_outputs), (255, 255));
    assert_eq!((usage.calls, usage.values), (3, 256));
    let program = schedule.into_compiled();
    assert_eq!(
        wavegraph_vm::verify(&program.bytecode, &program.outputs),
        Ok(usage)
    );
    let (&version, code) = program.bytecode.split_first().expect("version");
    assert_eq!(version, VERSION);
    let (_, code) = Op::decode(code).expect("source");
    let (bank, code) = Op::decode(code).expect("bank");
    assert_eq!(
        bank,
        Op::Call {
            object: 1,
            inputs: &[],
            outputs: 255
        }
    );
    let (sink, rest) = Op::decode(code).expect("sink");
    let inputs = (1..=255).collect::<Vec<u8>>();
    assert_eq!(
        sink,
        Op::Call {
            object: 2,
            inputs: &inputs,
            outputs: 0
        }
    );
    assert!(rest.is_empty());
}
