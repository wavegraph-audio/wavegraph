//! Check the boundary between the paired ramp mixer and the scalar loops.

#[path = "../build/graph.rs"]
mod graph;

const PATCH: &str = include_str!("../supersaw.wg");

#[test]
fn one_mixer_feeds_both_phases_and_one_control_frame_drives_both_consumers() {
    let [(_, block), (_, moving), (_, held), (_, sweep), (_, output)] =
        graph::compile(PATCH).expect("Super Saw");
    for call in [
        "stack()",
        "high_pass(",
        "decimate(",
        "controls()",
        "filter_amp(",
    ] {
        assert_eq!(block.matches(call).count(), 1, "{call} in {block}");
    }
    for call in ["sample()", "control()", "self.filter.process("] {
        assert_eq!(output.matches(call).count(), 1, "{call} in {output}");
    }

    // The VCA must keep running after the filter and velocity settle.
    let (setup, tick) = held.split_once("for frame in rest").expect("held loop");
    for call in ["sweep()", "velocity()"] {
        assert_eq!(moving.matches(call).count(), 1);
        assert_eq!(setup.matches(call).count(), 1);
        assert!(!tick.contains(call));
    }
    assert!(!setup.contains("amplitude()"));
    for body in [moving.as_str(), tick] {
        assert_eq!(body.matches("amplitude()").count(), 1);
        assert_eq!(body.matches("ControlFrame::new(").count(), 1);
    }

    // With constant gain the filter still changes at the output rate.
    let (setup, tick) = sweep.split_once("for frame in rest").expect("sweep loop");
    for call in ["velocity()", "amplitude()", "core::ops::Mul::mul("] {
        assert_eq!(setup.matches(call).count(), 1);
        assert!(!tick.contains(call));
    }
    assert_eq!(tick.matches("sweep()").count(), 1);
    assert!(!setup.contains("sweep()"));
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
