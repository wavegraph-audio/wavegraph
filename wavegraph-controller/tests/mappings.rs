//! Validate edited controller files with the same compiler Cargo runs.
#![forbid(unsafe_code)]

#[path = "../build/mapping.rs"]
mod mapping;

use mapping::Registry;
use std::path::Path;
use wavegraph_controller::{
    Control, Deck, Gesture, Mapping,
    mix_ultra::{Buttons, Input},
};

const ULTRA: &str = include_str!("../mappings/hercules/djcontrol-mix-ultra.toml");

#[test]
fn registry_rejects_ambiguous_names_across_brands() {
    let mut registry = Registry::default();
    registry
        .add(Path::new("hercules/djcontrol-mix-ultra.toml"), ULTRA)
        .expect("Ultra mapping");
    let other = r#"
        ble_names = ["DJCONTROL-MIX_ULTRA"]
        [notes]
        play = { channels = [1, 2], note = 7 }
    "#;
    let error = registry
        .add(Path::new("another/alias.toml"), other)
        .expect_err("same advertised name");
    assert!(error.contains("hercules/djcontrol-mix-ultra.toml"));
    registry.finish().expect("complete Ultra registry");
}

#[test]
fn invalid_controls_fail_before_codegen() {
    for (line, problem) in [
        ("repair_led = true", "unknown field"),
        ("led_on = 0", "led_on"),
        ("notes.play = { channels = [0, 2], note = 1 }", "channel"),
        ("cc.high = { channels = [1, 17], cc = 1 }", "channel"),
        ("master.browse = { channel = 1, cc = 128 }", "exceeds 127"),
        ("notes.play = { channels = [2, 2], note = 1 }", "both use"),
        (
            "notes.fx_mode = { channels = [2, 3], note = 1, led = true }",
            "no software",
        ),
        (
            "notes.fx_pads = { channels = [7, 8], notes = [0,1,2,3,4] }",
            "invalid note",
        ),
        (
            "notes.hot_cues = { channels = [7, 8], notes = [0,1,2,3,4,5,6,7,8] }",
            "invalid note",
        ),
        (
            "notes.hot_cues = { channels = [7, 8], notes = [1,1] }",
            "both use",
        ),
        (
            "notes.playback = { channels = [2, 3], note = 1 }",
            "unknown variant",
        ),
    ] {
        let source = format!("ble_names = [\"Example\"]\n{line}");
        let error = Registry::default()
            .add(Path::new("example/test.toml"), &source)
            .expect_err(line);
        assert!(error.contains(problem), "{line}: {error}");
    }
}

#[test]
fn advertised_mapping_drives_press_release_and_lamp() {
    let map = Mapping::from_ble_name(b"HERCULES DJControl-Mix_Ultra").expect("Ultra");
    assert_eq!(Mapping::from_ble_name(b"DJControl Mix Ultra"), Some(map));
    assert!(map.repair_leds());
    let mut buttons = Buttons::default();
    buttons[Deck::B].cue.register();
    let feedback = map.feedback(&buttons, 0);
    assert_eq!(feedback.messages().len(), 30);
    let cue = [0x92, 6, 127];
    assert!(feedback.messages().contains(&cue));
    assert_eq!(
        map.decode(&buttons, cue),
        Some(Gesture::Input(Input::Control(Control::Cue(Deck::B, true))))
    );
    buttons[Deck::B].cue.unregister();
    assert_eq!(map.decode(&buttons, cue), None);
    assert_eq!(
        map.decode(&buttons, [0x85, 6, 64]),
        Some(Gesture::Input(Input::Control(Control::Cue(Deck::B, false))))
    );
    assert!(map.feedback(&buttons, 0).messages().contains(&[0x92, 6, 0]));
    assert_eq!(map.decode(&buttons, [0x90, 0, 1]), Some(Gesture::Select));
    assert_eq!(map.decode(&buttons, [0x93, 0, 1]), Some(Gesture::Back));
}
