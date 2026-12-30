//! Validate edited controller files with the same compiler Cargo runs.
#![forbid(unsafe_code)]

#[path = "../build/mapping.rs"]
mod mapping;

use mapping::Registry;
use std::path::Path;
use wavegraph_controller::{
    Control, Deck, EqBand, Gesture, Jog, Mapping,
    panel::{ButtonLights, Buttons, Input, PadMode},
};

const ULTRA: &str = include_str!("../mappings/hercules/djcontrol-mix-ultra.toml");

#[test]
fn the_mapping_selects_wire_addresses_for_the_same_panel() {
    let ultra: &'static Mapping = Default::default();
    assert_eq!(Mapping::from_ble_name(b"DJControl Mix Ultra"), Some(ultra));
    assert_eq!(Mapping::from_ble_name(b"Unknown model"), None);
    let ddj = Mapping::from_ble_name(b"DDJ-200").expect("DDJ");
    let mut buttons = Buttons::default();
    buttons[Deck::A].play.register();
    let play = Input::Control(Control::PlayPause(Deck::A));
    let press = [0x90, 0x0b, 127];
    assert_eq!(ddj.decode(&buttons, press), Some(Gesture::Input(play)));
    assert_eq!(buttons.decode(press), None);
    assert_eq!(buttons.decode([0x91, 7, 127]), Some(play));
    assert_eq!(
        buttons.messages(0).as_slice(),
        ultra.feedback(&buttons, 0).messages()
    );

    let mut lights = ButtonLights::default();
    let frame = ddj.feedback(&buttons, 0);
    assert!(frame.messages().contains(&press));
    frame.apply(&mut lights, u32::MAX, |_| true);
    let mode = PadMode::HotCue;
    ddj.refresh_pads(&mut lights, Deck::A, mode);
    assert_eq!(frame.apply(&mut lights, u32::MAX, |m| m[0] == 0x97), 8);
    buttons.bind_loop_pads([Some(0), Some(7)]);
    assert_eq!(ddj.loop_pad_press(&buttons, [0x96, 0x10, 127]), None);
    assert_eq!(ddj.feedback(&buttons, 0).messages(), frame.messages());
}

#[test]
fn loop_pads_follow_each_decks_active_slot_and_require_registration() {
    let map = Mapping::from_ble_name(b"DJControl Mix Ultra").expect("Mix Ultra");
    let mut buttons = Buttons::default();
    assert_eq!(map.loop_pad_press(&buttons, [0x96, 0x10, 127]), None);
    assert_eq!(map.feedback(&buttons, 0).messages().len(), Buttons::LAMPS);
    buttons.bind_loop_pads([Some(1), Some(7)]);
    let mut lights = ButtonLights::default();
    let frame = map.ble_feedback(&buttons, 0, &mut lights);
    for (deck, status, mode, active) in [(Deck::A, 0x96, 0x91, 1), (Deck::B, 0x97, 0x92, 7)] {
        assert_eq!(
            map.decode(&buttons, [mode, 0x10, 127]),
            Some(Gesture::LeaveFx(deck))
        );
        assert_eq!(
            map.pad_mode_press([mode, 0x10, 127]),
            Some((deck, PadMode::Other))
        );
        for slot in 0..8 {
            let note = 0x10 | slot;
            let press = [status, note, 127];
            assert_eq!(map.decode(&buttons, press), None);
            assert_eq!(map.loop_pad_press(&buttons, press), Some((deck, slot)));
            assert!(frame.messages().contains(&[
                status,
                note,
                if slot == active { 127 } else { 0 }
            ]));
            for ignored in [
                [status, note, 0],
                [status & 0xef, note, 64],
                [status, 0x18 | slot, 127], // SHIFT + pad
                [status, 0x50 | slot, 127], // BOUNCE LOOP
            ] {
                assert_eq!(map.loop_pad_press(&buttons, ignored), None);
            }
        }
    }

    frame.apply(&mut lights, u32::MAX, |_| true);
    buttons.bind_loop_pads([None, Some(7)]);
    assert_eq!(
        map.loop_pad_press(&buttons, [0x96, 0x11, 1]),
        Some((Deck::A, 1))
    );
    let off = map.ble_feedback(&buttons, 0, &mut lights);
    assert_eq!(off.apply(&mut lights, u32::MAX, |_| false), 0);
    assert_eq!(
        off.apply(&mut lights, u32::MAX, |msg| msg == [0x96, 0x11, 0]),
        1
    );
    assert_eq!(off.apply(&mut lights, u32::MAX, |_| true), 0);
    lights.invalidate();
    let mut lit = Vec::new();
    off.apply(&mut lights, u32::MAX, |msg| {
        if msg[2] != 0 {
            lit.push(msg);
        }
        true
    });
    assert_eq!(lit, [[0x97, 0x17, 127]]);
}

#[test]
fn omitted_repair_interval_disables_only_background_writes() {
    let mut registry = Registry::default();
    let path = Path::new("hercules/djcontrol-mix-ultra.toml");
    let source = ULTRA.replace("repair_interval_ms = 20", "");
    registry.add(path, &source).expect("no interval required");
    let generated = registry.finish().expect("full mapping");
    assert!(generated.contains("repair_interval_ms: 0, lamps: &["));
    assert!(generated.contains("Binding::FxSelectors("));
}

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
        ("jog_ticks_per_turn = 0", "positive"),
        ("jog_encoding = \"unknown\"", "unknown variant"),
        (
            "cc.top = { channels = [1, 2], cc = 10, aliases = [10] }",
            "both use",
        ),
        (
            "cc.filter = { channels = [7, 7], cc = [23, 128] }",
            "exceeds 127",
        ),
        (
            "notes.cue = { channels = [1, 2], note = 6, led_on = 126 }",
            "requires led",
        ),
        (
            "notes.play = { channels = [1, 2], note = 7, led = true, led_on = 128 }",
            "led_on",
        ),
        ("repair_leds = true", "unknown field"),
        ("repair_interval_ms = 0", "must be positive"),
        ("led_method = \"unknown\"", "led_method"),
        ("led_gap_ms = 5", "led_gap_ms"),
        ("led_writes = \"forever\"", "led_writes"),
        ("led_dwell_ms = 20", "led_dwell_ms"),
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
            "notes.loop_mode = { channels = [2, 3], note = 16, led = true }",
            "no software",
        ),
        (
            "notes.loop_pads = { channels = [7, 8], notes = [0,1,2,3,4,5,6,7,8] }",
            "invalid note",
        ),
        (
            "notes.loop_pads = { channels = [7, 8], notes = [16,16] }",
            "both use",
        ),
        (
            "notes.fx_pads = { channels = [7, 8], notes = [0,1,2,3,4] }",
            "invalid note",
        ),
        (
            "notes.fx_selectors = { channels = [7, 8], notes = [36] }",
            "invalid note",
        ),
        (
            "notes.fx_selectors = { channels = [7, 8], notes = [36,37,38,39,40] }",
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
fn reject_lamp_overflow_and_numbered_alias_collisions() {
    let mut registry = Registry::default();
    let source = r#"
        ble_names = ["Example"]
        ble_unit_numbers = true
        [notes]
        hot_cues = { channels = [1, 2], notes = [0,1,2,3,4,5,6,7], led = true }
    "#;
    registry
        .add(Path::new("example/unit.toml"), source)
        .expect("numbered units");
    let alias = "ble_names = [\"Example_16\"]\nmaster.browse = { channel = 1, cc = 1 }";
    assert!(
        registry
            .add(Path::new("example/alias.toml"), alias)
            .expect_err("numbered collision")
            .contains("also matches")
    );

    let full = format!(
        "{source}\nclear_cues = {{ channels = [3, 4], notes = [0,1,2,3,4,5,6,7], led = true }}\n\
         play = {{ channels = [1, 2], note = 8, led = true }}\n\
         cue = {{ channels = [1, 2], note = 9, led = true }}\n\
         sync = {{ channels = [1, 2], note = 10, led = true }}\n\
         loop_pads = {{ channels = [5, 6], notes = [0,1,2,3,4,5,6,7], led = true }}"
    );
    let path = Path::new("example/full.toml");
    Registry::default().add(path, &full).expect("54 lamps");
    let overflow = format!("{full}\nfx_pads = {{ channels = [1, 2], notes = [11], led = true }}");
    assert!(
        Registry::default()
            .add(path, &overflow)
            .expect_err("56 lamps")
            .contains("at most 54")
    );
}

#[test]
fn ddj_decks_have_separate_pads_and_filters_and_use_only_the_coarse_cc() {
    for name in [b"DDJ-200".as_slice(), b"DDJ-FLX2"] {
        let map = Mapping::from_ble_name(name).expect("DDJ");
        assert_eq!(map.repair_interval_ms().map(|ms| ms.get()), Some(40));
        let empty = Buttons::default();
        let mut buttons = Buttons::default();
        for (deck, status, pads, filter) in
            [(Deck::A, 0x90, 0x97_u8, 0x17), (Deck::B, 0x91, 0x99, 0x18)]
        {
            let cc = status | 0x20;
            let control = |action| Some(Gesture::Input(Input::Control(action)));
            for (v, tempo) in [(0, 127), (63, 64), (64, 64), (127, 0)] {
                assert_eq!(
                    map.decode(&empty, [cc, 0, v]),
                    control(Control::Tempo(deck, tempo))
                );
            }
            for (channel, id, action) in [
                (cc, 7, Control::Eq(deck, EqBand::High, 42)),
                (cc, 11, Control::Eq(deck, EqBand::Mid, 42)),
                (cc, 15, Control::Eq(deck, EqBand::Low, 42)),
                (cc, 19, Control::Volume(deck, 42)),
                (0xb6, filter, Control::Filter(deck, 42)),
                (0xb6, 31, Control::Crossfader(42)),
            ] {
                assert_eq!(map.decode(&empty, [channel, id, 42]), control(action));
                assert_eq!(map.decode(&empty, [channel, id | 32, 42]), None);
            }
            for (id, value, shifted, gesture) in [
                (0x21, 65, false, Jog::Ring(1)),
                (0x23, 63, false, Jog::Ring(-1)),
                (0x22, 64, false, Jog::Top(0)),
                (0x29, 0, true, Jog::Top(-64)),
            ] {
                assert_eq!(
                    map.decode(&empty, [cc, id, value]),
                    control(Control::Jog {
                        deck,
                        shifted,
                        gesture
                    })
                );
            }
            buttons[deck].play.register();
            buttons[deck].cue.register();
            buttons[deck].sync.register();
            assert_eq!(
                map.decode(&buttons, [status, 0x58, 127]),
                Some(Gesture::Input(Input::Sync(deck)))
            );
            for (key, action) in [
                (0x0b, Control::PlayPause(deck)),
                (0x47, Control::Stutter(deck)),
                (0x0c, Control::Cue(deck, true)),
                (0x48, Control::Rewind(deck)),
            ] {
                assert_eq!(map.decode(&empty, [status, key, 127]), None);
                assert_eq!(map.decode(&buttons, [status, key, 127]), control(action));
            }
            assert_eq!(
                map.decode(&empty, [status & 0xef, 0x48, 64]),
                control(Control::Cue(deck, false))
            );
            for slot in 0..8 {
                buttons[deck].hot_cues[usize::from(slot)].register();
                for (channel, clear) in [(pads, false), (pads.saturating_add(1), true)] {
                    assert_eq!(
                        map.decode(&buttons, [channel, slot, 127]),
                        control(Control::HotCue { deck, slot, clear })
                    );
                    for release in [[channel, slot, 0], [channel & 0xef, slot, 64]] {
                        assert_eq!(
                            map.decode(&empty, release),
                            control(Control::HotCueRelease { deck, slot })
                        );
                    }
                }
                assert!(
                    map.feedback(&buttons, 0)
                        .messages()
                        .contains(&[pads, slot, 127])
                );
            }
        }
        assert_eq!(map.feedback(&buttons, 0).messages().len(), 22);
    }
}

#[test]
fn advertised_mapping_drives_press_release_and_lamp() {
    let map = Mapping::from_ble_name(b"HERCULES DJControl-Mix_Ultra").expect("Ultra");
    assert_eq!(Mapping::from_ble_name(b"DJControl Mix Ultra"), Some(map));
    assert!(map.repair_leds());
    assert_eq!(map.repair_interval_ms().map(|ms| ms.get()), Some(20));
    let mut buttons = Buttons::default();
    buttons[Deck::B].cue.register();
    let feedback = map.feedback(&buttons, 0);
    assert_eq!(feedback.messages().len(), Buttons::LAMPS);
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
