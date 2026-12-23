//! Check the generated voice and a change to its signal routing.

#[path = "../build/graph.rs"]
mod graph;

const PATCH: &str = include_str!("../fm.wg");

#[test]
fn each_clock_advances_once_even_when_its_output_branches() {
    let voice = graph::compile(PATCH).expect("FM voice");
    for call in [
        "volume()",
        "brightness()",
        "pitch()",
        "bend(",
        "carrier_step(",
        "mod_step(",
        "modulate(",
        "offset(",
        "self.carrier.tick(",
        "amplify(",
    ] {
        assert_eq!(voice.matches(call).count(), 1, "{call} in {voice}");
    }

    // Swap the two level envelopes at their destinations. The source
    // clocks keep their bindings, but the generated arguments must change.
    let swapped = PATCH
        .replace("brightness.out offset.level", "volume.out offset.level")
        .replace("volume.out amp.level", "brightness.out amp.level");
    let swapped = graph::compile(&swapped).expect("alternate routing");
    assert_ne!(swapped, voice);
    assert_eq!(
        voice
            .replace("offset(s7, s1)", "offset(s7, s0)")
            .replace("amplify(s9, s0,", "amplify(s9, s1,"),
        swapped
    );
}

#[test]
fn feedback_needs_the_delay_inside_the_operator() {
    let cycle = PATCH
        .replace("    node zero Zero\n", "")
        .replace("zero.out modulator.offset", "offset.out modulator.offset");
    let error = graph::compile(&cycle).expect_err("instantaneous feedback loop");
    assert!(error.message.contains("cycle"), "{error}");
}
