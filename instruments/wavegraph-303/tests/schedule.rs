//! Check that the WGL connections govern all three generated schedules.

#[path = "../build/graph.rs"]
mod graph;

const PATCH: &str = include_str!("../tb303.wg");

#[test]
fn each_state_advances_once_even_at_a_fan_out() {
    let [(_, contours), (_, voice), (_, output)] = graph::compile(PATCH).expect("303");
    let once = |body: &str, call: &str| {
        assert_eq!(body.matches(call).count(), 1, "{call} in {body}");
    };
    for call in [
        "rates()",
        "env.decay(",
        "env.amplitude(",
        "env.accent(",
        "Contours::new(",
    ] {
        once(&contours, call);
        once(&voice, call);
    }
    let (setup, body) = voice
        .split_once("for (frame, sample)")
        .expect("sample loop");
    once(setup, "rates()");
    for call in [
        "glide(",
        "oscillator(",
        "cutoff(",
        "ladder(",
        "coupling(",
        "vca(",
    ] {
        once(body, call);
    }
    for call in ["muffler.sample(", "overdrive.sample(", "outputs("] {
        once(&output, call);
    }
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
