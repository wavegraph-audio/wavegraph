//! A single playback path feeds the optional tone graph.

#[path = "../build/graph.rs"]
mod graph;

const PATCH: &str = include_str!("../sampler.wg");

#[test]
fn one_playhead_drives_a_whole_frame_before_the_tone_graph() {
    let [(_, voice), (_, tone)] = graph::compile(PATCH).expect("sampler graph");
    for call in [
        "self.playhead()",
        "Window::interpolate(",
        "self.velocity(",
        "self.fade(",
        "self.tone.process(",
    ] {
        assert_eq!(voice.matches(call).count(), 1, "{call} in {voice}");
        assert!(!tone.contains(call));
    }
    for call in [
        "frame()",
        "self.amplitude()",
        "self.sweep()",
        "self.low_pass(",
        "amplify(",
    ] {
        assert!(!voice.contains(call));
        assert_eq!(tone.matches(call).count(), 1, "{call} in {tone}");
    }
}

#[test]
fn rewiring_the_playback_gains_keeps_the_tone_graph_intact() {
    // These Q15 operations round separately. The order must follow the
    // cables, even when declarations stay in their original order.
    let swapped = PATCH
        .replace("pcm.out hit.audio", "pcm.out tail.audio")
        .replace("hit.out tail.audio", "tail.out hit.audio")
        .replace("tail.out tone.audio", "hit.out tone.audio");
    let [(_, voice), (_, tone)] = graph::compile(PATCH).expect("sampler graph");
    let [(_, reversed), (_, same_tone)] = graph::compile(&swapped).expect("rewired voice");
    let velocity_first = |body: &str| {
        body.find("self.velocity(").expect("velocity") < body.find("self.fade(").expect("fade")
    };
    assert!(velocity_first(&voice));
    assert!(!velocity_first(&reversed));
    assert_eq!(tone, same_tone);
}

#[test]
fn the_envelope_instances_own_their_clocks_and_the_cables_choose_their_jobs() {
    let original = graph::compile(PATCH).expect("sampler graph");
    let renamed = PATCH.replace("volume", "loudness");
    assert_eq!(graph::compile(&renamed).expect("local alias"), original);

    let crossed = PATCH
        .replace("sweep.out low.envelope", "volume.out low.envelope")
        .replace("volume.out amp.level", "sweep.out amp.level");
    let alternate = graph::compile(&crossed).expect("exchanged envelopes");
    assert_eq!(original[0], alternate[0]);
    assert_ne!(original[1], alternate[1]);
    graph::compile(&PATCH.replace("instance=Adsr.2", "instance=Adsr.1"))
        .expect_err("two envelopes cannot share one clock");
}
