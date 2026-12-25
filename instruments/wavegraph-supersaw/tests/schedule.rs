//! Check the boundary between the paired ramp mixer and the scalar loops.

#[path = "../build/graph.rs"]
mod graph;

const PATCH: &str = include_str!("../supersaw.wg");

#[test]
fn one_mixer_feeds_both_phases_and_one_control_frame_drives_both_consumers() {
    use wavegraph_compiler::build::{
        Kernel,
        Placement::{Setup, Tick},
    };

    let [block, moving, held, sweep, output] = graph::plans(PATCH).expect("Super Saw");
    // Keep the seven ramps in one native call. Both oversampled phases
    // pass through the high-pass and decimator before the output loop.
    assert!(
        block.steps().map(|(_, k, p)| (k, p)).eq([
            "stack",
            "high_pass",
            "decimate",
            "controls",
            "filter_amp"
        ]
        .map(|name| (Kernel::Tick(name), Tick)))
    );

    // Both the coefficient and the level must read the same control frame.
    assert!(output.steps().all(|(_, _, p)| p == Tick));
    assert!(
        output
            .steps()
            .filter_map(|(_, k, _)| match k {
                Kernel::Tick(name) => Some(name),
                Kernel::Pure(_) => None,
            })
            .eq(["sample", "control", "self.filter.process"])
    );
    let [_, frame, coefficients, level, _, _] =
        <&[_; 6]>::try_from(output.source().operations()).expect("six output operations");
    assert!(frame.outputs.contains(&coefficients.inputs[0].index()));
    assert_eq!(level.inputs, coefficients.inputs);

    // Only the binding promises change. In filter, velocity, ADSR, gain,
    // frame order, the ADSR keeps moving after the sweep settles. When
    // gain settles first, the sweep must continue instead.
    assert!(core::ptr::eq(moving.source(), held.source()));
    assert!(core::ptr::eq(moving.source(), sweep.source()));
    assert!(moving.steps().map(|(_, _, p)| p).eq([Tick; 5]));
    assert!(
        held.steps()
            .map(|(_, _, p)| p)
            .eq([Setup, Setup, Tick, Tick, Tick])
    );
    assert!(
        sweep
            .steps()
            .map(|(_, _, p)| p)
            .eq([Tick, Setup, Setup, Setup, Tick])
    );
}

#[test]
fn moving_the_vca_before_the_low_pass_only_changes_the_output_loop() {
    // These routings differ while a note decays because the filter
    // remembers previous inputs. Both are well typed.
    let before = PATCH
        .replace("sample.out low.in", "amp.out low.in")
        .replace("low.out amp.in", "sample.out amp.in")
        .replace("outlet audio amp.out", "outlet audio low.out");
    let original = graph::compile(PATCH).expect("factory routing");
    let swapped = graph::compile(&before).expect("VCA before filter");
    assert_eq!(original[..4], swapped[..4]);
    assert_ne!(original[4], swapped[4]);
}
