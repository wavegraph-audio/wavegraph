//! Check that the WGL connections govern all three generated schedules.

#[path = "../build/graph.rs"]
mod graph;

const PATCH: &str = include_str!("../tb303.wg");

#[test]
fn each_state_advances_once_even_at_a_fan_out() {
    use wavegraph_compiler::build::{
        Kernel::{Pure, Tick},
        Placement,
    };
    let [contours, voice, output] = graph::plans(PATCH).expect("303");

    // During silence and playback the same envelope clocks must run. Only
    // the rate calculation can move ahead of the first sample.
    for plan in [&contours, &voice] {
        for (kernel, place) in [
            (Pure("rates"), Placement::Setup),
            (Tick("env.decay"), Placement::Tick),
            (Tick("env.amplitude"), Placement::Tick),
            (Tick("env.accent"), Placement::Tick),
            (Pure("Contours::new"), Placement::Tick),
        ] {
            let mut occurrences = plan.steps().filter(|&(_, k, _)| k == kernel);
            assert_eq!(occurrences.next().expect("contour operation").2, place);
            assert!(occurrences.next().is_none());
        }
    }

    // Fan-out must read the exact same value. Counting producer calls
    // alone would miss a correctly typed cable from the wrong source.
    assert!(
        voice
            .steps()
            .filter_map(|(_, k, _)| match k {
                Tick(name) => Some(name),
                Pure(_) => None,
            })
            .eq([
                "glide",
                "env.decay",
                "env.amplitude",
                "env.accent",
                "cutoff",
                "oscillator",
                "ladder",
                "coupling"
            ])
    );
    let input = |kernel, port: usize| {
        let (op, _, place) = voice
            .steps()
            .find(|&(_, k, _)| k == kernel)
            .expect("voice operation");
        assert_eq!(place, Placement::Tick);
        op.inputs[port]
    };
    let levels = input(Tick("cutoff"), 0);
    assert_eq!(levels, input(Pure("vca"), 1));
    assert!(
        voice
            .steps()
            .any(|(op, k, _)| k == Pure("Contours::new") && op.outputs.contains(&levels.index()))
    );

    assert!(output.steps().map(|(_, k, _)| k).eq([
        Tick("voice"),
        Tick("muffler.sample"),
        Tick("overdrive.sample"),
        Pure("outputs")
    ]));
    let [_, muffler, drive, taps] = <&[_; 4]>::try_from(output.source().operations())
        .expect("voice, muffler, overdrive, and output taps");
    assert!(muffler.outputs.contains(&drive.inputs[0].index()));
    assert_eq!(taps.inputs[0], drive.inputs[0]);
    assert!(drive.outputs.contains(&taps.inputs[1].index()));
    assert!(output.steps().all(|(_, _, p)| p == Placement::Tick));
}

#[test]
fn rewiring_the_accent_changes_both_contour_paths() {
    let [contours, voice, output] = graph::compile(PATCH).expect("303");
    let patch = PATCH.replace("decay.out accent.envelope", "gate.out accent.envelope");
    let [preview, playing, taps] = graph::compile(&patch).expect("gate into accent");
    assert_ne!(preview, contours);
    assert_ne!(playing, voice);
    assert_eq!(taps, output);
}

#[test]
fn moving_the_clean_tap_only_changes_the_output_stage() {
    let [contours, voice, output] = graph::compile(PATCH).expect("303");
    let patch = PATCH.replace("muffler.out taps.clean", "voice.out taps.clean");
    let [preview, playing, taps] = graph::compile(&patch).expect("tap before Muffler");
    assert_eq!(preview, contours);
    assert_eq!(playing, voice);
    assert_ne!(taps, output);
}
