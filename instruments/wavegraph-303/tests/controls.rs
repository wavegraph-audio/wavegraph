//! The rack and encoder presentations of the 303 filter controls.
#![cfg(feature = "ui")]

use wavegraph_303::{
    Message, Parameter,
    ui::{
        cutoff::{self, Change, Drag, Gesture},
        dial, encoder, rack, resonance,
    },
};

#[test]
fn every_live_dial_traverses_the_same_twenty_angles_in_both_directions() {
    use encoder::{Knob, Position};

    for &knob in Knob::direct() {
        let (lo, hi) = knob.limits();
        let tip = |position: Position| knob.indication(position, None).pointer;
        for (start, end, direction) in [(lo, hi, 1), (hi, lo, -1)] {
            let mut value = Position::new(start);
            for click in 1..=20 {
                let next = knob.turn_direct(value, direction);
                let reference = Knob::Resonance.turn_direct(
                    Position::new(if direction > 0 { 0 } else { 100 }),
                    click * direction,
                );
                assert_eq!(
                    tip(next),
                    Knob::Resonance.indication(reference, None).pointer
                );
                assert_ne!(tip(value), tip(next));
                assert_ne!(value.detent(), next.detent());
                assert_eq!(
                    next,
                    knob.turn_direct(Position::new(start), click * direction)
                );
                value = next;
            }
            assert_eq!(value, Position::new(end));
            assert_eq!(knob.turn_direct(value, direction), value);
        }
        assert_eq!(knob.turn_direct(Position::new(lo), i8::MAX).detent(), hi);
        assert_eq!(knob.turn_direct(Position::new(hi), i8::MIN).detent(), lo);
        for detent in lo..=hi {
            let value = Position::new(detent);
            assert_eq!(knob.turn_direct(value, 0), value);
            let next = knob.turn_direct(value, 1);
            if next.detent() < hi {
                assert_eq!(knob.turn_direct(next, -1), value);
                assert_ne!(tip(value), tip(next));
            }
        }
    }
}

#[test]
fn indirect_controls_keep_their_single_fine_step() {
    use encoder::{Knob, Position};

    for knob in Knob::ALL
        .into_iter()
        .filter(|knob| !Knob::direct().contains(knob))
    {
        let (lo, _) = knob.limits();
        assert_eq!(
            knob.turn_direct(Position::new(lo), 1).detent(),
            knob.turn(lo, 1)
        );
    }
}

#[test]
fn fine_motion_preserves_the_native_value_and_the_captured_instance() -> Result<(), &'static str> {
    use wavegraph_303::ui::cutoff::Gesture::{Begin, Cancel};
    let (mut drag, begin) = Drag::begin("tb303.2", 707.25, 30.0).expect("valid capture");
    assert_eq!(begin.target.entity, "tb303.2");
    assert_eq!(begin.target.parameter, Parameter::Cutoff);
    assert_eq!(begin.gesture, Begin);
    assert_eq!(drag.move_to(30.0, false), None);
    assert_eq!(drag.move_to(f32::NAN, false), None);
    let edit = drag.move_to(29.0, true).expect("one fine pixel");
    let Gesture::Change(change) = edit.gesture else {
        return Err("expected a live change");
    };
    assert_eq!(edit.target, begin.target);
    assert!((change.hz - (707.25 + 0.12 * (721.0 - 694.0))).abs() < 0.001);
    assert_eq!(change.message(), Message::CutoffHz(change.hz));
    let cancel = drag.cancel();
    assert_eq!(cancel.target, begin.target);
    assert_eq!(cancel.gesture, Cancel);
    Ok(())
}

#[test]
fn resonance_uses_the_same_linear_scale_for_readback_fine_drags_and_encoder_turns() {
    for cc in 0..=127 {
        let setting = Parameter::Resonance.message(cc);
        assert_eq!(dial::position(setting), Some(f32::from(cc)));
    }
    let (mut drag, begin) =
        dial::Drag::capture("tb303.2", resonance::from_encoder(53), 40.0).expect("53 percent");
    assert_eq!(begin.target.parameter, Parameter::Resonance);
    assert_eq!(begin.gesture, dial::Gesture::Begin);
    assert_eq!(drag.move_to(40.0, false), None);
    let fine = drag.move_to(39.0, true).expect("one fine pixel");
    assert_eq!(fine.target, begin.target);
    assert!(
        matches!(fine.gesture, dial::Gesture::Change(Message::Resonance(v)) if (v - (0.53 + 0.12 / 127.0)).abs() < 0.000_001)
    );
    let top = drag.move_to(-500.0, false).expect("top");
    assert_eq!(
        top.gesture,
        dial::Gesture::Change(resonance::from_encoder(100))
    );
    assert!(drag.move_to(-510.0, false).is_none());
    assert!(drag.move_to(-509.0, true).is_some());
    let bottom = drag.move_to(500.0, false).expect("bottom");
    assert_eq!(
        bottom.gesture,
        dial::Gesture::Change(resonance::from_encoder(0))
    );
    assert_eq!(drag.end().target, begin.target);
    for invalid in [
        Message::Resonance(f32::NAN),
        Message::Resonance(-0.01),
        Message::Resonance(1.01),
        Message::Reset,
    ] {
        assert!(dial::Drag::capture(1, invalid, 0.0).is_none());
    }
}

#[test]
fn encoder_and_pointer_agree_at_their_shared_frequencies() {
    for (index, &hz) in Parameter::MIDI_CUTOFF.iter().enumerate() {
        assert_eq!(
            cutoff::position(f32::from(hz)),
            f32::from(u8::try_from(index).expect("MIDI index"))
        );
    }
    let (mut drag, _) = Drag::begin(2, 500.0, 10.0).expect("500 Hz");
    let high = drag.move_to(-1024.0, false).expect("upper endpoint");
    assert_eq!(high.gesture, Gesture::Change(Change::from_encoder(42)));
    assert!(drag.move_to(-1025.0, false).is_none());
    assert!(drag.move_to(-1024.0, true).is_some());
    assert!(Drag::begin(2, f32::NAN, 0.0).is_none());
}

#[test]
fn envelope_dials_follow_every_midi_value_and_stop_at_the_panel_limits() {
    assert_eq!(encoder::Knob::EnvMod.message(0), Message::EnvOctaves(0.0));
    assert_eq!(
        encoder::Knob::EnvMod.message(u8::MAX),
        Message::EnvOctaves(6.0)
    );
    assert_eq!(encoder::Knob::Decay.message(0), Message::DecaySeconds(0.05));
    assert_eq!(
        encoder::Knob::Decay.message(u8::MAX),
        Message::DecaySeconds(2.0)
    );
    for parameter in [Parameter::EnvMod, Parameter::Decay] {
        let (mut drag, _) = dial::Drag::capture(2, parameter.message(0), 0.0).expect("capture");
        for cc in 1..=127 {
            let position = f32::from(cc);
            let setting = parameter.message(cc);
            assert!((dial::position(setting).expect("dial position") - position).abs() < 0.000_02);
            let edit = drag.move_to(-position, false).expect("one MIDI interval");
            assert_eq!(edit.gesture, dial::Gesture::Change(setting));
        }
        assert!(drag.move_to(-200.0, false).is_none());
    }

    // Patches can set voice values outside the travel of the physical dials.
    for (setting, stop) in [
        (Message::EnvOctaves(-1.0), 0.0),
        (Message::EnvOctaves(8.0), 127.0),
        (Message::DecaySeconds(0.0), 0.0),
        (Message::DecaySeconds(3.0), 127.0),
    ] {
        assert_eq!(dial::position(setting), Some(stop));
        let (mut drag, _) = dial::Drag::capture(2, setting, 20.0).expect("pegged dial");
        assert!(drag.move_to(20.0, false).is_none());
    }
    for invalid in [Message::EnvOctaves(f32::NAN), Message::DecaySeconds(-0.1)] {
        assert!(dial::Drag::capture(2, invalid, 20.0).is_none());
    }
}

#[test]
fn overdrive_and_attack_fill_the_lower_row_up_to_the_muffler() {
    let mut row = encoder::cells().filter(|cell| cell.y != 0);
    let drive = row.next().expect("overdrive");
    let attack = row.next().expect("attack");
    assert_eq!(drive.knob, encoder::Knob::Overdrive);
    assert_eq!(attack.knob, encoder::Knob::Attack);
    assert_eq!((drive.x, drive.y, drive.width), (0, 32, 56));
    assert_eq!((attack.x, attack.y, attack.width), (56, 32, 40));
    assert_eq!((drive.encoder, attack.encoder), (None, None));
    assert!(row.next().is_none());
}

#[test]
fn the_two_presentations_identify_cutoff_from_their_authored_geometry() {
    for layout in [
        rack::Layout::Folded,
        rack::Layout::Expanded { compact: 0.0 },
    ] {
        let dial = layout.dial((8.0, 24.0), 1).expect("cutoff dial");
        assert_eq!(dial.parameter, Parameter::Cutoff);
        assert!(dial.contains(dial.center.0, dial.center.1));
        assert!(!dial.contains(dial.center.0 + 22.0, dial.center.1));
        let res = layout.dial((8.0, 24.0), 2).expect("resonance dial");
        assert_eq!(res.parameter, Parameter::Resonance);
        assert!(res.contains(res.center.0, res.center.1));
        assert!(!res.contains(dial.center.0, dial.center.1));
        assert!(
            !layout
                .dial((8.0, 24.0), 0)
                .expect("tune")
                .contains(dial.center.0, dial.center.1)
        );
    }
    let cell = encoder::cells()
        .find(|cell| cell.encoder == Some(0))
        .expect("first direct encoder");
    assert_eq!(cell.knob.parameter(), Parameter::Cutoff);
    assert_eq!((cell.x, cell.y, cell.width), (40, 0, 40));
    let res = encoder::cells()
        .find(|cell| cell.encoder == Some(1))
        .expect("second direct encoder");
    assert_eq!(res.knob.parameter(), Parameter::Resonance);
    assert_eq!((res.x, res.y, res.width), (80, 0, 40));
}
