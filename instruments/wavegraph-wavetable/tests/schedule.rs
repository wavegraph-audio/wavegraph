//! Check the boundary between event-rate inputs and the per-key graph.

#[path = "../build/graph.rs"]
mod graph;

const PATCH: &str = include_str!("../wavetable.wg");

#[test]
fn share_bank_and_controls_but_clock_each_sounding_key() {
    let voice = graph::compile(PATCH).expect("wavetable voice");
    let (setup, tick) = voice.split_once("mix(").expect("sample loop");
    for call in ["bank()", "scan()", "motion_timing(", "amp_timing()"] {
        assert_eq!(setup.matches(call).count(), 1, "{call} in {setup}");
        assert!(!tick.contains(call), "{call} in {tick}");
    }
    for call in [
        "key.cursor(",
        "key.motion(",
        "Travel::position(",
        "key.phase()",
        "key.lookup(",
        "key.volume(",
        "key.amplify(",
    ] {
        assert_eq!(tick.matches(call).count(), 1, "{call} in {tick}");
        assert!(!setup.contains(call), "{call} in {setup}");
    }
}

#[test]
fn envelope_routing_follows_the_wires_and_state_follows_the_instance() {
    let voice = graph::compile(PATCH).expect("wavetable voice");
    let renamed = PATCH.replace("volume", "loudness");
    assert_eq!(graph::compile(&renamed).expect("renamed alias"), voice);

    // Crossing the two ADSR outputs changes which signal selects a frame
    // and which sets the gain. Binding both to one clock is invalid.
    let crossed = PATCH
        .replace("motion.out position.level", "volume.out position.level")
        .replace("volume.out amp.level", "motion.out amp.level");
    assert_ne!(graph::compile(&crossed).expect("crossed envelopes"), voice);
    let duplicate = PATCH.replace("instance=Adsr.2", "instance=Adsr.1");
    graph::compile(&duplicate).expect_err("shared envelope state");
}
