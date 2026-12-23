//! Verify that the fused graph preserves the four independently tuned strings.

#[path = "../build/graph.rs"]
mod graph;

const PATCH: &str = include_str!("../guitar.wg");

#[test]
fn one_articulation_frame_drives_four_independent_reads() {
    let voice = graph::compile(PATCH).expect("Guitar voice");
    for call in [
        "frame()",
        "pitch(",
        "self.root.sample(",
        "self.body.sample(",
        "self.edge.sample(",
        "self.air.sample(",
        "root_gain(",
        "body_gain(",
        "edge_gain(",
        "air_gain(",
        "sum(",
        "velocity(",
    ] {
        assert_eq!(voice.matches(call).count(), 1, "{call} in {voice}");
    }

    // A local rename must leave the instance's delay line attached.
    let renamed = PATCH
        .replace("body String", "wood String")
        .replace("body.", "wood.");
    assert_eq!(graph::compile(&renamed).expect("renamed string"), voice);
}

#[test]
fn rerouting_the_strings_changes_only_their_gain_inputs() {
    // Swap two audio cables while leaving both gain contours in place.
    // The four strings must still advance in the same order and share pitch.
    let swapped = PATCH
        .replace("root.out fundamental.audio", "air.out fundamental.audio")
        .replace("air.out treble.audio", "root.out treble.audio");
    let original = graph::compile(PATCH).expect("factory patch");
    let alternate = graph::compile(&swapped).expect("rewired patch");
    let changed: Vec<_> = original
        .lines()
        .zip(alternate.lines())
        .filter(|(before, after)| before != after)
        .collect();
    assert_eq!(changed.len(), 2);
    for gain in ["root_gain(", "air_gain("] {
        assert!(
            changed
                .iter()
                .any(|(a, b)| a.contains(gain) && b.contains(gain))
        );
    }
}
