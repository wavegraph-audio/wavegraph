//! Resolve different views of a single WGL file without sharing instance state.

use wavegraph_compiler::{Module, NodeSpec};

const VOICE: NodeSpec = NodeSpec {
    inputs: &[],
    outputs: &["out"],
};

#[test]
fn forwarded_outlets_report_the_original_cable_and_full_instance_path() {
    // The outer export sorts before the child in the link table. Diagnosing
    // the first export visited would point at an entirely valid cable.
    let chain = "patch Inner
                     outlet signal missing.out
                 end
                 patch Outer
                     node child Inner
                     outlet signal child.signal
                 end
                 node layer Outer";
    let stereo = format!("{chain}\noutput left layer.signal\noutput right layer.signal");
    let midi = format!("{chain}\ninlet key\noutlet snare layer.signal keys=38");
    let rack = Module::parse(&stereo).expect("valid rack syntax");
    let notes = Module::parse(&midi).expect("valid note syntax");
    for error in [
        rack.rack(|_| None).expect_err("unknown signal source"),
        notes.notes().expect_err("unknown note source"),
    ] {
        assert_eq!(error.line, 2);
        assert!(error.message.contains("layer.child.missing"), "{error}");
    }
}

#[test]
fn one_module_can_rebind_a_rack_and_its_source_after_a_catalog_error() {
    let module = Module::parse(
        "node layer Voice
         output left layer.audio
         output right layer.audio
         patch Voice
             outlet audio osc.out
             node osc voice instance=voice.1
         end",
    )
    .expect("forward definition");

    // A catalog mismatch belongs to the original outlet inside the child.
    let wrong = NodeSpec {
        outputs: &["other"],
        ..VOICE
    };
    let error = module.rack(|_| Some(wrong)).expect_err("missing out");
    assert_eq!(error.line, 5);
    assert!(error.message.contains("layer.osc.out"), "{error}");

    // Both views bind the same ID in their own scope and select bus zero.
    let voice = module.source("Voice", |_| Some(VOICE)).expect("source");
    let rack = module.rack(|_| Some(VOICE)).expect("rack");
    assert_eq!(voice.nodes()[0].alias, "osc");
    assert_eq!(rack.nodes()[0].alias, "layer.osc");
    assert_eq!(rack.nodes()[0].line, 6);
    assert_eq!(rack.outputs(), &[voice.outputs()[0].1; 2]);
    assert_eq!(
        rack.into_compiled().bytecode,
        voice.into_compiled().bytecode
    );
}

#[cfg(feature = "build")]
#[test]
fn a_forwarded_control_reports_the_child_outlet_that_names_the_sender() {
    use wavegraph_compiler::build::messages::{Control, Inlet, Native};

    let module = Module::parse(
        "patch Child
             inlet key
             outlet note key.wrong
         end
         patch Lead
             inlet key
             node layer Child
             node osc voice
             connect key.out layer.key
             connect layer.note osc.level
             outlet audio osc.out
         end",
    )
    .expect("valid definitions");
    let error = module
        .scheduled_bindings(
            "Lead",
            &[Control::new::<u8>("key", "u8")],
            &[(
                "voice",
                Native::processor(VOICE, [Inlet::of::<u8>("level")]),
            )],
            "Voice",
            &["synth"],
        )
        .expect_err("the inlet exposes key.out");
    assert_eq!(error.line, 3);
    assert!(error.message.contains("layer.key.wrong"), "{error}");
}

#[cfg(feature = "build")]
#[test]
fn nested_message_routes_keep_signal_indices_across_maps_and_gains() {
    use wavegraph_compiler::build::messages::{Inlet, Native, Step, schedule_module};

    let module = Module::parse(
        "patch Layer
             inlet key
             connect key.out voice.2.level
             outlet dry inside.out
             node inside voice instance=voice.2
         end
         patch Duo
             inlet value
             node child Layer
             gain half child.dry 64
             connect value.out wide.1.in
             connect convert.out voice.1.level
             connect wide.1.out child.key
             node convert wide instance=wide.1
             node outside voice instance=voice.1
             mix sum half.out voice.1.out
             outlet audio sum.out
         end",
    )
    .expect("forward references");
    let controls = [Inlet::of::<u8>("value")];
    let catalog = [
        ("wide", Native::map(<u16 as From<u8>>::from)),
        (
            "voice",
            Native::processor(VOICE, [Inlet::of::<u16>("level")]),
        ),
    ];
    let patch = schedule_module(&module, "Duo", &controls, &catalog)
        .expect("two receivers")
        .into_compiled();

    // The map converts once for both cables. The outer receiver is wired
    // first even though the inner voice owns the first signal state slot.
    let deliver = |node| Step::Deliver {
        node,
        inlet: "level",
        input: 1,
    };
    assert_eq!(
        patch.routes[0].steps,
        [
            Step::Map {
                kind: "wide",
                input: 0,
                output: 1
            },
            deliver(1),
            deliver(0)
        ]
    );
    assert_eq!(patch.signals.nodes[0].instance(), Some("voice.2"));
    assert_eq!(patch.signals.nodes[1].instance(), Some("voice.1"));

    // Only the gain consumes a signal value between the two voice calls.
    assert_eq!(
        patch.signals.bytecode,
        [
            1, // v1
            1, 0, 0, 1, // child.inside
            2, 0, 64, // half
            1, 1, 0, 1, // outside
            3, 1, 2, // sum
        ]
    );
}
