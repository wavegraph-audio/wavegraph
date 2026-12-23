//! Check the boundaries and the two loop bodies emitted from the real patch.

#[path = "../build/graph.rs"]
mod graph;

const PATCH: &str = include_str!("../hoover.wg");

#[test]
fn the_bank_separates_the_shared_clocks_from_each_keys_clocks() {
    let [(_, block), (_, ramp), (_, held)] = graph::compile(PATCH).expect("Hoover graph");
    assert_eq!(
        block,
        "{\n    let s0 = modulation();\n    let s1 = bank(s0);\n    ensemble(s1)\n}"
    );

    // A level held at L3 fixes pitch and cutoff. The phase accumulator,
    // filter memories, and current modulation frame must still advance.
    for (code, sustained) in [(&ramp, false), (&held, true)] {
        let (setup, body) = code.split_once("for (frame, out)").expect("a voice loop");
        for call in ["envelope()", "pitch(", "tone.filter_coefficient("] {
            assert_eq!(setup.contains(call), sustained, "{call}");
            assert_eq!(body.contains(call), !sustained, "{call}");
            assert_eq!(code.matches(call).count(), 1);
        }
        for call in [
            "phase(",
            "modulation()",
            "high_pass(",
            "low_pass(",
            "amplify(",
        ] {
            assert_eq!(body.matches(call).count(), 1, "{call}");
        }
    }
}

#[test]
fn rewiring_a_wave_changes_both_loops_without_moving_the_chorus() {
    let [(_, block), (_, ramp), (_, held)] = graph::compile(PATCH).expect("original");
    let swapped = PATCH
        .replace("pulse.out dco.pulse", "pulse.out dco.sub")
        .replace("sub.out dco.sub", "sub.out dco.pulse");
    let [(_, new_block), (_, new_ramp), (_, new_held)] =
        graph::compile(&swapped).expect("new mix order");
    assert_eq!(block, new_block);
    for (old, new) in [(ramp, new_ramp), (held, new_held)] {
        assert_ne!(old, new);
        assert_eq!(
            old.replace("Frame::mix(s4, s5, s6, s7)", "Frame::mix(s4, s7, s6, s5)"),
            new
        );
    }
}

#[test]
fn one_clock_cannot_be_bound_to_two_nodes() {
    let doubled = PATCH
        .replace(
            "node phase Phase",
            "node phase Phase\n    node extra Phase\n    connect pitch.out extra.step",
        )
        .replace("phase.out sub.phase", "extra.out sub.phase");
    let error = graph::compile(&doubled).expect_err("two phase advances in a single frame");
    assert!(error.message.contains("binding for Phase"));
}
