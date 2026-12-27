//! Drive the panel through the same events delivered by the VIBE SDK.
use super::{BUTTON, Controls, ENCODER, Event, MIDI, NOTE, Page, TOUCH, Tool};
use wavegraph_303::Parameter;

fn emit(c: &mut Controls, kind: u8, id: u8, down: bool, midi: [u8; 3], value: f32) {
    c.event(&Event {
        kind,
        id,
        down: u8::from(down),
        midi,
        value,
    });
}

fn turn(c: &mut Controls, id: u8, delta: f32) {
    emit(c, ENCODER, id, false, [0; 3], delta);
}

fn button(c: &mut Controls, id: u8, down: bool) {
    emit(c, BUTTON, id, down, [0; 3], 0.);
}

fn finger(c: &mut Controls, phase: u8, x: u16, y: u16) {
    emit(
        c,
        TOUCH,
        phase,
        false,
        [0; 3],
        f32::from(y) * 512.0 + f32::from(x),
    );
}

#[test]
fn browse_in_place_and_only_change_the_strip_on_real_shift_release() {
    use crate::instrument::Instrument::{Tb303, Tr808, Tr909};
    let mut c = Controls::new();
    c.settings.levels[0] = 47;
    c.settings.muted[0] = true;
    button(&mut c, 0, true);
    emit(&mut c, NOTE, 47, true, [0; 3], 1.);
    button(&mut c, 6, true);
    turn(&mut c, 4, 1.);
    assert_eq!(c.channel, 0);
    assert_eq!(c.instrument(0), Tb303);
    assert_eq!(c.picker.expect("open").choice, Tr808);
    assert_eq!(c.live_note(), Some((47, 127)));

    // The host can take SHIFT for its own navigation.
    emit(&mut c, BUTTON, 6, false, [0; 3], -1.);
    assert!(!c.picker.expect("latched").held);
    button(&mut c, 6, false);
    button(&mut c, 17, true);
    assert!(c.picker.is_none());
    assert_eq!(c.instrument(0), Tb303);
    assert!(c.settings.note_route.source().is_some());

    button(&mut c, 6, true);
    turn(&mut c, 4, 2.);
    button(&mut c, 6, false);
    assert_eq!(c.instrument(0), Tr909);
    assert_eq!(c.channel, 0);
    assert!(c.live_note().is_none());
    assert!(c.settings.note_route.source().is_none());
    assert_eq!(c.settings.levels[0], 47);
    assert!(c.settings.muted[0]);
    assert!(c.picker.is_none());
}

#[test]
fn tap_to_load_and_menu_recall_preserve_both_kits_and_the_other_strips() {
    use crate::instrument::Instrument::{Tb303, Tr808, Tr909};
    let mut c = Controls::new();
    tap(&mut c, 16, 12);
    tap(&mut c, 125, 82);
    assert_eq!(c.instrument(0), Tr808);
    let initial = c.settings.kits[2].levels[0];
    c.settings.kits[0].levels[0] = 17;
    button(&mut c, 19, true);
    turn(&mut c, 6, 1.);
    assert_eq!(c.instrument(0), Tr808);
    button(&mut c, 24, true);
    assert_eq!(c.instrument(0), Tr909);
    c.settings.kits[0].levels[0] = 38;
    c.assign(0, Tb303);
    c.assign(0, Tr808);
    assert_eq!(c.settings.kits[0].levels[0], 17);
    assert_eq!(c.settings.kits[2].levels[0], initial);
    c.assign(0, Tr909);
    assert_eq!(c.settings.kits[0].levels[0], 38);
}

#[test]
fn changing_focus_releases_the_live_audition_and_keeps_the_output_assignment() {
    let mut c = Controls::new();
    let [first, second, ..] = crate::output::BASS_TRACKS;
    assert_eq!(c.settings.note_route.source(), None);
    button(&mut c, 0, true);
    emit(&mut c, NOTE, 48, true, [0, 0, 0], 1.);
    assert_eq!(c.settings.note_route.source(), Some(first));
    turn(&mut c, 4, 0.5);
    assert_eq!(c.channel, 0);
    turn(&mut c, 4, 0.5);
    assert_eq!(c.channel, 1);
    assert_eq!(c.settings.note_route.source(), Some(first));
    assert!(c.settings.notes[0].note.is_none());
    assert!(c.overlay > 0);
    emit(&mut c, NOTE, 60, true, [0, 0, 0], 1.);
    emit(&mut c, NOTE, 48, false, [0, 0, 0], 0.);
    assert_eq!(c.live_note().map(|n| n.0), Some(60));
    emit(&mut c, NOTE, 97, true, [0, 0, 0], 1.);
    assert_eq!(c.live_note().map(|n| n.0), Some(97));
    button(&mut c, 0, true);
    assert_eq!(c.settings.note_route.source(), Some(second));
    turn(&mut c, 4, 2.);
    assert_eq!(c.settings.note_route.source(), Some(second));
    button(&mut c, 0, true);
    assert_eq!(c.settings.note_route.source(), None);
}

#[test]
fn all_notes_off_respects_the_midi_source_and_channel() {
    let mut c = Controls::new();
    emit(&mut c, NOTE, 48, true, [0, 0, 0], 1.);
    emit(&mut c, NOTE, 48, true, [3, 2, 0], 0.5);
    emit(&mut c, MIDI, 0, false, [0xb4, 123, 0], 0.);
    assert_eq!(c.live_note(), Some((48, 64)));
    emit(&mut c, MIDI, 0, false, [0xb3, 123, 0], 0.);
    assert_eq!(c.live_note(), Some((48, 127)));
    emit(&mut c, NOTE, 48, false, [0, 0, 0], 0.);
    assert_eq!(c.live_note(), None);
}

#[test]
fn mixer_fader_drag_stays_on_its_channel_and_survives_mute() {
    let mut c = Controls::new();
    button(&mut c, 2, true);
    assert!(matches!(c.page, Page::Mix));
    finger(&mut c, 0, 45, 190);
    assert_eq!(c.settings.levels[0], 19);
    finger(&mut c, 1, 433, 175);
    assert_eq!(c.settings.levels, [34, 127, 127, 127]);
    finger(&mut c, 2, 433, 175);
    finger(&mut c, 0, 67, 264);
    assert_eq!(c.settings.muted, [true, false, false, false]);
    turn(&mut c, 0, -4.);
    button(&mut c, 3, true);
    assert_eq!(c.settings.levels[0], 30);
    assert!(!c.settings.muted[0]);
}

#[test]
fn resonance_drag_uses_the_captured_native_value_and_shift_fine_motion() {
    let mut c = Controls::new();
    let parameter = Parameter::Resonance;
    c.automation[0][parameter as usize] = 91;
    finger(&mut c, 0, 200, 117);
    finger(&mut c, 1, 25, 116);
    let value = |c: &Controls| c.settings.bass[0].program.resonance;
    assert!((value(&c) - 92.0 / 127.0).abs() < f32::EPSILON);
    button(&mut c, 6, true);
    finger(&mut c, 1, 25, 115);
    assert!((value(&c) - 92.12 / 127.0).abs() < f32::EPSILON);
    finger(&mut c, 2, 25, 115);
    turn(&mut c, 1, 1.0);
    assert_eq!(value(&c), 0.74);
}

#[test]
fn bass_switch_stops_and_second_encoder_row_edit_the_selected_voice() {
    let mut c = Controls::new();
    let other = c.settings.bass[1].program;
    button(&mut c, 4, true);
    assert_eq!(c.row[0], 1);
    turn(&mut c, 3, -127.);
    assert_eq!(
        c.settings.bass[0].program.midi_value(Parameter::Overdrive),
        0
    );
    finger(&mut c, 0, 450, 51);
    assert_eq!(c.row[0], 2);
    assert_eq!(
        c.settings.bass[0].program.midi_value(Parameter::Waveform),
        127
    );
    finger(&mut c, 0, 200, 233);
    assert_eq!(
        c.settings.bass[0].program.midi_value(Parameter::Muffler),
        64
    );
    turn(&mut c, 1, 1.);
    assert_eq!(
        c.settings.bass[0].program.midi_value(Parameter::Muffler),
        127
    );
    assert_eq!(c.settings.bass[1].program, other);
}

#[test]
fn drum_gain_captures_the_original_voice_and_stop_forgets_pending_strikes() {
    let mut c = Controls::new();
    turn(&mut c, 4, 3.);
    turn(&mut c, 5, 4.);
    turn(&mut c, 3, -7.);
    assert_eq!(c.settings.kits[3].levels, [64, 64, 64, 64, 57, 64]);
    finger(&mut c, 0, 187, 260);
    finger(&mut c, 1, 420, 240);
    finger(&mut c, 2, 420, 240);
    assert_eq!(c.settings.kits[3].levels, [64, 64, 127, 64, 57, 64]);
    turn(&mut c, 4, -1.);
    turn(&mut c, 5, 5.);
    button(&mut c, 6, true);
    turn(&mut c, 5, 12.);
    button(&mut c, 6, false);
    assert_eq!(c.settings.kits[2].levels, [64, 64, 64, 64, 64, 76]);
    button(&mut c, 4, true);
    emit(&mut c, NOTE, 36, true, [9, 1, 0], 1.);
    assert_eq!(c.settings.hits[2][0], (1, 127));
    assert_eq!(c.settings.hits[2][5], (1, 112));
    button(&mut c, 22, true);
    assert_eq!(c.settings.hits[2][0].1, 0);
    assert_eq!(c.settings.hits[2][5].1, 0);
    button(&mut c, 4, true);
    assert_eq!(c.settings.hits[2][5], (2, 112));
}

#[test]
fn factory_patterns_keep_independent_channels_and_slots() {
    let mut c = Controls::new();
    turn(&mut c, 4, 3.);
    button(&mut c, 5, true);
    assert!(matches!(c.page, Page::Seq));
    assert!(!c.settings.transport.playing());
    button(&mut c, 24, true);
    assert_eq!(c.patterns.cell(3, 0, 0), None);
    turn(&mut c, 6, 1.);
    assert_eq!(c.patterns.slots(), [0, 0, 0, 1]);
    assert_eq!(
        c.patterns.score.get(3, 1).cells,
        [crate::edit::Edit::INHERIT; 64]
    );
    turn(&mut c, 6, -1.);
    assert_eq!(c.patterns.cell(3, 0, 0), None);
    finger(&mut c, 0, 70, 120);
    finger(&mut c, 2, 70, 120);
    assert!(c.patterns.cell(3, 0, 0).is_some());
    button(&mut c, 23, true);
    assert!(c.settings.transport.playing());
    button(&mut c, 22, true);
    assert!(!c.settings.transport.playing());
}

fn tap(c: &mut Controls, x: u16, y: u16) {
    finger(c, 0, x, y);
    finger(c, 2, x, y);
}

#[test]
fn poly_tracks_non_priority_releases_duplicate_owners_and_seventh_note() {
    use crate::instrument::Instrument;
    let mut c = Controls::new();
    tap(&mut c, 16, 10);
    tap(&mut c, 80, 181);
    assert_eq!(c.instrument(0), Instrument::Poly);
    let held = |c: &Controls| c.settings.keys[0].map(|key| key.map(|k| k.note.number));
    for pitch in 60..=66 {
        emit(&mut c, NOTE, pitch, true, [0; 3], 0.75);
    }
    assert_eq!(held(&c), [66, 65, 64, 63, 62, 61].map(Some));
    emit(&mut c, NOTE, 62, false, [0; 3], 0.);
    assert_eq!(held(&c), [66, 65, 64, 63, 61, 60].map(Some));
    emit(&mut c, NOTE, 61, true, [3, 2, 0], 1.);
    assert_eq!(held(&c), [61, 66, 65, 64, 63, 60].map(Some));
    emit(&mut c, NOTE, 66, true, [0; 3], 1.);
    emit(&mut c, MIDI, 0, false, [0xb3, 123, 0], 0.);
    assert_eq!(held(&c), [66, 65, 64, 63, 61, 60].map(Some));
    turn(&mut c, 4, 1.);
    assert_eq!(held(&c), [None; 6]);
}

#[test]
fn chord_selector_and_synth_patches_stay_local_to_the_strip() {
    use crate::{instrument::Instrument, poly::Chord, synth::Page::Tone};
    let mut c = Controls::new();
    c.assign(0, Instrument::Poly);
    c.assign(1, Instrument::Poly);
    let initial = c.settings.poly[0];
    let mono = c.settings.synth[0];
    turn(&mut c, 0, 4.);
    turn(&mut c, 5, 0.75);
    button(&mut c, 6, true);
    turn(&mut c, 5, -1.);
    button(&mut c, 6, false);
    assert_eq!(c.settings.chord[0], Chord::Minor11);
    assert_eq!(c.synth_patch(0).selector(Tone), initial.selector(Tone));
    assert_eq!(c.settings.chord[1], Chord::Off);
    let edited = c.synth_patch(0);
    assert_ne!(edited, initial);
    assert_eq!(c.synth_patch(1), initial);
    c.assign(0, Instrument::Mono);
    assert_eq!(c.synth_patch(0), mono);
    c.assign(0, Instrument::Poly);
    assert_eq!(c.synth_patch(0), edited);
    assert_eq!(c.settings.chord[0], Chord::Minor11);
    tap(&mut c, 45, 90);
    assert_eq!(c.settings.chord[0], Chord::Off);
}

#[test]
fn monosynth_encoder_pages_preserve_pwm_and_independent_contours() {
    use crate::{
        instrument::Instrument,
        synth::Page::{Amp, Filter, Tone},
    };

    let mut c = Controls::new();
    button(&mut c, 6, true);
    turn(&mut c, 4, 3.);
    button(&mut c, 6, false);
    assert_eq!(c.instrument(0), Instrument::Mono);
    assert_eq!(c.fifth_label(), c"PAGE");
    assert_eq!(c.settings.synth[0].value(Tone, 0).as_str(), "1250 Hz");
    assert_eq!(c.settings.synth[0].label(Tone, 2), "PWM AMT");
    turn(&mut c, 5, -1.);
    assert_eq!(c.settings.synth[0].wave_name(), "SAWTOOTH");
    assert_eq!(c.settings.synth[0].position(Tone, 3), None);
    turn(&mut c, 3, -127.);
    turn(&mut c, 5, 1.);
    assert_eq!(c.settings.synth[0].value(Tone, 3).as_str(), "1.6 Hz");
    turn(&mut c, 3, -127.);
    assert_eq!(c.settings.synth[0].label(Tone, 2), "SHAPE");

    button(&mut c, 4, true);
    assert_eq!(c.synth_page[0], Amp);
    turn(&mut c, 2, -9.);
    button(&mut c, 4, true);
    assert_eq!(c.synth_page[0], Filter);
    turn(&mut c, 2, 5.);
    let independent = c.settings.synth[0].envelope(Filter);
    assert_eq!(independent.sustain_percent, 33);
    turn(&mut c, 5, -1.);
    assert_eq!(c.settings.synth[0].envelope(Filter).sustain_percent, 61);
    turn(&mut c, 2, 1.);
    turn(&mut c, 5, 1.);
    assert_eq!(c.settings.synth[0].envelope(Filter), independent);
    assert_eq!(c.settings.synth[0].envelope(Amp).sustain_percent, 62);
    button(&mut c, 4, true);
    assert_eq!(c.synth_page[0], Tone);
}

#[test]
fn mono_touch_gestures_cannot_leak_between_controls_or_copies() {
    use crate::{
        instrument::Instrument,
        synth::Page::{Amp, Filter, Tone},
    };

    let mut c = Controls::new();
    tap(&mut c, 16, 10);
    tap(&mut c, 80, 148);
    assert_eq!(c.instrument(0), Instrument::Mono);
    let factory = c.settings.synth[0];
    finger(&mut c, 0, 180, 227);
    assert_eq!(c.settings.synth[0].position(Tone, 1), Some((50, 100)));
    finger(&mut c, 1, 60, 100);
    assert_eq!(c.settings.synth[0].position(Tone, 1), Some((100, 100)));
    button(&mut c, 4, true);
    finger(&mut c, 1, 180, 255);
    assert_eq!(c.settings.synth[0].envelope(Amp), factory.envelope(Amp));
    finger(&mut c, 2, 180, 255);

    tap(&mut c, 400, 150);
    finger(&mut c, 0, 300, 252);
    turn(&mut c, 5, -1.);
    finger(&mut c, 1, 300, 202);
    assert_eq!(c.settings.synth[0].envelope(Filter), factory.envelope(Amp));
    finger(&mut c, 2, 300, 202);
    tap(&mut c, 400, 52);
    assert_eq!(c.settings.synth[0].envelope(Filter).sustain_percent, 0);

    c.assign(1, Instrument::Mono);
    finger(&mut c, 0, 300, 227);
    let edited = c.settings.synth[0];
    turn(&mut c, 4, 1.);
    finger(&mut c, 1, 300, 202);
    assert_eq!(c.settings.synth[1], factory);
    c.assign(0, Instrument::Tb303);
    c.assign(0, Instrument::Mono);
    assert_eq!(c.settings.synth[0], edited);
}

fn pad(c: &mut Controls, step: u8, velocity: u8) {
    emit(
        c,
        NOTE,
        36_u8.checked_add(step).expect("pad"),
        velocity != 0,
        [9, 1, 0],
        f32::from(velocity) / 127.,
    );
}

#[test]
fn a_new_bass_line_supports_step_entry_gates_accents_and_slides() {
    let mut c = Controls::new();
    button(&mut c, 5, true);
    let original = c.patterns.cell(0, 0, 0);
    assert!(original.is_some());
    button(&mut c, 4, true);
    // Turn to New in Tools. The first press only confirms the target.
    turn(&mut c, 0, 10.);
    button(&mut c, 24, true);
    assert_eq!(c.patterns.cell(0, 0, 0), original);
    button(&mut c, 24, true);
    assert!(!c.patterns.tools);
    assert!((0..64).all(|step| c.patterns.cell(0, step, 0).is_none()));
    assert!(c.patterns.score.get(0, 0).cells[0].blank());

    button(&mut c, 21, true);
    for note in [36, 43] {
        emit(&mut c, NOTE, note, true, [0, 0, 0], 0.5);
        emit(&mut c, NOTE, note, false, [0, 0, 0], 0.);
    }
    assert_eq!(c.patterns.cursor(0), 2);
    turn(&mut c, 0, -2.);
    button(&mut c, 6, true);
    turn(&mut c, 1, -2.);
    turn(&mut c, 3, 44.);
    button(&mut c, 6, false);
    assert_eq!(c.patterns.shuffle.amount(), 44);
    button(&mut c, 11, true);
    button(&mut c, 12, true);
    let cell = c.patterns.cell(0, 0, 0).expect("first note");
    assert!(cell.slide);
    assert_eq!(
        (cell.note.number, cell.note.velocity, cell.gate),
        (36, 116, 4)
    );
    assert_eq!(c.patterns.cell(0, 1, 0).expect("next note").note.number, 43);
    assert!(c.patterns.score.get(0, 0).cells[0].blank());

    button(&mut c, 13, true);
    let undone = c.patterns.cell(0, 0, 0).expect("first note");
    assert!(!undone.slide);
    assert_eq!(undone.note, cell.note);
    assert_eq!(undone.gate, 4);
    assert!(!c.patterns.can_undo(0));
    button(&mut c, 22, true);
    assert!(!c.patterns.recording);
}

#[test]
fn holding_a_step_groups_velocity_changes_and_clamping_cannot_erase_a_hit() {
    let mut c = Controls::new();
    turn(&mut c, 4, 3.);
    button(&mut c, 5, true);
    let kick = c.patterns.cell(3, 0, 0).expect("kick");
    pad(&mut c, 0, 92);
    turn(&mut c, 2, 100.);
    pad(&mut c, 0, 0);
    assert_eq!(c.patterns.cell(3, 0, 0), Some(kick));

    assert!(c.patterns.cell(3, 1, 0).is_none());
    pad(&mut c, 1, 103);
    turn(&mut c, 2, -7.);
    turn(&mut c, 2, -14.);
    pad(&mut c, 1, 0);
    assert_eq!(
        c.patterns.cell(3, 1, 0).expect("new kick").note.velocity,
        82
    );
    assert!(c.pad_light(1, None).1 > 0.);
    button(&mut c, 13, true);
    assert!(c.patterns.cell(3, 1, 0).is_none());

    // Dragging away from the snare still adjusts the captured snare.
    finger(&mut c, 0, 72, 150);
    finger(&mut c, 1, 310, 130);
    finger(&mut c, 2, 310, 130);
    assert_eq!(
        c.patterns.cell(3, 0, 1).expect("added snare").note.velocity,
        108
    );
    assert_eq!(c.patterns.cell(3, 0, 0), Some(kick));
    assert_ne!(c.pad_light(0, Some(0)), c.pad_light(0, None));

    // Switching instruments cancels a pending tap including the release.
    pad(&mut c, 0, 90);
    turn(&mut c, 4, -1.);
    pad(&mut c, 0, 0);
    assert!(c.patterns.cell(3, 0, 1).is_some());
}

#[test]
fn recording_uses_the_sounding_slot_and_rejects_an_old_run() {
    let mut c = Controls::new();
    let meters = super::Meters::new();
    let mut rack = crate::rack::Rack::new(48_000.);
    button(&mut c, 5, true);
    button(&mut c, 23, true);
    rack.sequence.transport(c.settings.transport);
    rack.render(&mut [0.; 128]);
    meters.publish(&rack, [0; 4], c.patterns.assignments());
    button(&mut c, 21, true);
    let hit = Event {
        kind: NOTE,
        id: 55,
        down: 1,
        midi: [2, 2, 0],
        value: 1.,
    };
    c.event_at(&hit, &meters);
    assert_eq!(c.patterns.cell(0, 0, 0).expect("overdub").note.number, 55);
    turn(&mut c, 6, 1.);
    let before = c.patterns.score.get(0, 1).cells;
    c.event_at(&hit, &meters);
    assert_eq!(c.patterns.score.get(0, 1).cells, before);
    assert_eq!(c.patterns.status(0), "WAIT FOR BAR");
    assert_eq!(c.live_note(), Some((55, 127)));

    turn(&mut c, 6, -1.);
    button(&mut c, 22, true);
    button(&mut c, 23, true);
    button(&mut c, 21, true);
    c.event_at(&Event { id: 67, ..hit }, &meters);
    assert_eq!(c.patterns.cell(0, 0, 0).expect("unchanged").note.number, 55);
    turn(&mut c, 4, 3.);
    assert!(!c.patterns.recording);
    button(&mut c, 21, true);
    assert_eq!(c.pad_light(6, None).1, 0.);
    assert!(c.pad_light(5, None).1 > 0.);
}

#[test]
fn loop_end_grows_with_duplicate_and_shortening_preserves_the_tail() {
    let mut c = Controls::new();
    button(&mut c, 5, true);
    c.patterns.tool(0, Tool::New);
    c.patterns.tool(0, Tool::New);
    assert_eq!(c.patterns.length(0), 16);
    pad(&mut c, 0, 75);
    pad(&mut c, 0, 0);
    c.patterns.tool(0, Tool::Duplicate);
    assert_eq!(c.patterns.length(0), 32);
    assert_eq!(c.patterns.cell(0, 16, 0).expect("copied").note.velocity, 75);
    button(&mut c, 6, true);
    tap(&mut c, 330, 45);
    assert_eq!(c.patterns.length(0), 16);
    turn(&mut c, 2, -1.);
    assert_eq!(c.patterns.length(0), 15);
    button(&mut c, 6, false);
    assert_eq!(c.patterns.cell(0, 16, 0).expect("kept").note.velocity, 75);
    button(&mut c, 13, true);
    assert_eq!(c.patterns.length(0), 16);
    tap(&mut c, 330, 45);
    turn(&mut c, 0, 15.);
    tap(&mut c, 290, 45);
    emit(&mut c, NOTE, 40, true, [0, 0, 0], 1.);
    assert_eq!(c.patterns.cursor(0), 0);
    assert_eq!(c.patterns.cell(0, 15, 0).expect("entry").note.number, 40);
}

#[test]
fn physical_and_touch_record_share_save_and_transport_rules() {
    let mut c = Controls::new();
    button(&mut c, 5, true);
    button(&mut c, 6, true);
    tap(&mut c, 296, 47);
    assert!(c.take_save_request());
    assert!(!c.take_save_request());
    button(&mut c, 21, true);
    assert!(c.take_save_request());
    button(&mut c, 23, true);
    tap(&mut c, 296, 47);
    assert!(!c.take_save_request());
    assert!(!c.patterns.recording);
    assert_eq!(c.patterns.status(0), "STOP TO SAVE");
    emit(&mut c, super::SAVE, 0, false, [0; 3], 0.);
    assert!(c.take_save_request());
}

#[test]
fn row_rotation_is_local_and_undo_restores_inheritance() {
    let mut c = Controls::new();
    turn(&mut c, 4, 3.);
    button(&mut c, 5, true);
    let before = c.patterns.score.get(3, 0).cells;
    let kick = c.patterns.cell(3, 0, 0);
    // Mark the first beat and rotate the kick row by one sixteenth.
    tap(&mut c, 210, 75);
    turn(&mut c, 0, 3.);
    button(&mut c, 6, true);
    turn(&mut c, 0, 1.);
    button(&mut c, 6, false);
    assert_eq!(c.patterns.cell(3, 1, 0), kick);
    assert!(c.patterns.cell(3, 0, 0).is_none());
    let after = c.patterns.score.get(3, 0).cells;
    assert_eq!(after[4..], before[4..]);
    for edit in &after[..4] {
        for v in 1..6 {
            assert_eq!(edit.drum(v), None);
        }
    }
    tap(&mut c, 430, 74);
    assert_eq!(c.patterns.score.get(3, 0).cells, before);
}

fn blank_poly(c: &mut Controls, instrument: crate::instrument::Instrument) {
    c.assign(0, instrument);
    button(c, 5, true);
    c.patterns.tool(0, Tool::New);
    c.patterns.tool(0, Tool::New);
}

fn pitches(c: &Controls, step: usize) -> [Option<(u8, u8)>; 6] {
    c.patterns.score.get(0, 0).cells[step]
        .voicing()
        .map(|n| n.map(|n| (n.number, n.velocity)))
}

#[test]
fn record_an_arbitrary_voicing_on_last_release_and_undo_as_one_step() {
    use crate::instrument::Instrument::{Guitar, Hoover, Poly, Supersaw};
    for instrument in [Poly, Hoover, Guitar, Supersaw] {
        record_six(instrument);
    }
}

fn record_six(instrument: crate::instrument::Instrument) {
    let mut c = Controls::new();
    blank_poly(&mut c, instrument);
    button(&mut c, 21, true);
    for (pitch, velocity) in [(69, 43u8), (74, 50), (37, 56), (54, 99), (45, 88), (53, 91)] {
        emit(
            &mut c,
            NOTE,
            pitch,
            true,
            [2, 2, 0],
            f32::from(velocity) / 127.,
        );
    }
    assert_eq!(
        c.settings.keys[0].map(|key| key.map(|k| k.note.number)),
        [53, 45, 54, 37, 74, 69].map(Some)
    );
    emit(&mut c, NOTE, 81, true, [0; 3], 0.75);
    assert_eq!(c.patterns.status(0), "CHORD FULL");
    emit(&mut c, NOTE, 54, true, [0; 3], 1.);
    assert_eq!(
        pitches(&c, 0),
        [(37, 56), (45, 88), (53, 91), (54, 127), (69, 43), (74, 50)].map(Some)
    );
    emit(&mut c, MIDI, 0, false, [0xb2, 123, 0], 0.);
    emit(&mut c, NOTE, 81, false, [0; 3], 0.);
    assert_eq!(c.patterns.cursor(0), 0);
    emit(&mut c, NOTE, 54, false, [0; 3], 0.);
    assert_eq!(c.patterns.cursor(0), 1);
    assert_eq!(pitches(&c, 1), [None; 6]);
    button(&mut c, 13, true);
    assert!(c.patterns.cell(0, 0, 0).is_none());
}

#[test]
fn editing_one_note_can_cross_a_neighbor_without_losing_gate_velocity_or_tie() {
    let mut c = Controls::new();
    blank_poly(&mut c, crate::instrument::Instrument::Hoover);
    assert_eq!(c.labels()[5], c"NOTES");
    button(&mut c, 5, true);
    assert_eq!(c.labels()[5], c"GRID");
    for pitch in [55, 43, 59, 78, 84, 91] {
        emit(&mut c, NOTE, pitch, true, [0; 3], 0.5);
        emit(&mut c, NOTE, pitch, false, [0; 3], 0.);
    }
    emit(&mut c, NOTE, 60, true, [0; 3], 0.5);
    assert_eq!(c.patterns.status(0), "CHORD FULL");
    emit(&mut c, NOTE, 60, false, [0; 3], 0.);
    button(&mut c, 6, true);
    turn(&mut c, 1, -3.);
    button(&mut c, 6, false);
    button(&mut c, 12, true);
    turn(&mut c, 1, -4.);
    turn(&mut c, 5, 4.);
    turn(&mut c, 2, 17.);
    assert_eq!(
        pitches(&c, 0),
        [
            Some((43, 64)),
            Some((59, 64)),
            Some((60, 81)),
            Some((78, 64)),
            Some((84, 64)),
            Some((91, 64))
        ]
    );
    button(&mut c, 6, true);
    emit(&mut c, NOTE, 43, true, [0; 3], 1.);
    button(&mut c, 6, false);
    assert_eq!(c.live_note(), None);
    let step = c.patterns.cell(0, 0, 0).expect("other five pitches");
    assert_eq!((step.note.number, step.gate, step.slide), (59, 3, true));
    assert_eq!(c.patterns.pitch(0), 60);
    tap(&mut c, 120, 135);
    tap(&mut c, 440, 225);
    assert_eq!(
        pitches(&c, 0),
        [
            Some((59, 64)),
            Some((78, 64)),
            Some((84, 64)),
            Some((91, 64)),
            None,
            None
        ]
    );
    tap(&mut c, 43, 264);
    assert_eq!(c.patterns.cursor(0), 1);
    pad(&mut c, 0, 100);
    pad(&mut c, 0, 0);
    assert_eq!(c.patterns.cursor(0), 0);
    assert_eq!(pitches(&c, 0)[3], Some((91, 64)));
    button(&mut c, 5, true);
    assert_eq!(c.labels()[5], c"NOTES");
}

#[test]
fn live_sixteenths_group_released_keys_but_not_the_next_trip_around_a_one_step_loop() {
    use crate::instrument::Instrument;
    let mut c = Controls::new();
    blank_poly(&mut c, Instrument::Poly);
    c.patterns.turn_length(0, -15);
    let mut rack = crate::rack::Rack::new(48_000.);
    rack.assign(0, Instrument::Poly, 0);
    rack.sequence.set_length(0, 0, 1);
    let meters = super::Meters::new();
    button(&mut c, 23, true);
    button(&mut c, 21, true);
    rack.sequence.transport(c.settings.transport);
    let hit = |c: &mut Controls, id| {
        let ev = Event {
            kind: NOTE,
            id,
            down: 1,
            midi: [0; 3],
            value: 1.,
        };
        c.event_at(&ev, &meters);
        c.event_at(&Event { down: 0, ..ev }, &meters);
    };
    rack.render(&mut [0.; 128]);
    meters.publish(&rack, [0; 4], c.patterns.assignments());
    hit(&mut c, 65);
    hit(&mut c, 51);
    assert_eq!(
        pitches(&c, 0),
        [Some((51, 127)), Some((65, 127)), None, None, None, None]
    );
    rack.render(&mut [0.; 6000]);
    meters.publish(&rack, [0; 4], c.patterns.assignments());
    hit(&mut c, 75);
    assert_eq!(
        pitches(&c, 0),
        [Some((75, 127)), None, None, None, None, None]
    );
    button(&mut c, 13, true);
    assert_eq!(pitches(&c, 0)[1], Some((65, 127)));
}

#[test]
fn hoover_preset_touch_pages_and_knobs_address_the_same_strip() {
    use crate::instrument::Instrument;
    let mut c = Controls::new();
    tap(&mut c, 16, 10);
    tap(&mut c, 80, 214);
    assert_eq!(c.instrument(0), Instrument::Hoover);
    let original = c.settings.hoover[0];
    assert_eq!(original, wavegraph_hoover::Patch::PRESETS[0].1);
    tap(&mut c, 422, 52);
    assert_eq!(c.settings.hoover[0], wavegraph_hoover::Patch::PRESETS[2].1);
    button(&mut c, 4, true);
    turn(&mut c, 1, -3.);
    assert_eq!(c.settings.hoover[0].times[1], 75);
    tap(&mut c, 336, 151);
    finger(&mut c, 0, 60, 252);
    finger(&mut c, 1, 174, 202);
    assert_eq!(c.settings.hoover[0].pulse_wave, 3);
    turn(&mut c, 5, -2.);
    finger(&mut c, 1, 100, 220);
    assert_eq!(c.settings.hoover[0], original);
    assert_eq!(c.settings.hoover[1], original);
}

#[test]
fn supersaw_touch_preset_and_encoder_edits_stay_on_the_selected_strip() {
    use crate::{instrument::Instrument, supersaw::Patch, synth::Page as Bank};

    let mut c = Controls::new();
    tap(&mut c, 16, 10);
    tap(&mut c, 80, 266);
    assert_eq!(c.instrument(0), Instrument::Supersaw);
    assert_eq!(c.settings.supersaw[0], Patch::INITIAL);
    turn(&mut c, 0, 2.);
    assert_eq!(c.settings.supersaw[0].position(Bank::Tone, 0), (82, 127));
    tap(&mut c, 180, 252);
    assert_eq!(c.settings.supersaw[0].position(Bank::Tone, 1), (0, 127));
    finger(&mut c, 0, 420, 230);
    finger(&mut c, 1, 420, 210);
    finger(&mut c, 2, 420, 210);
    assert_eq!(c.settings.supersaw[0].position(Bank::Tone, 3), (44, 127));
    tap(&mut c, 230, 150);
    assert_eq!(c.saw_page[0], Bank::Amp);
    let filter = c.settings.supersaw[0].envelope(Bank::Filter);
    tap(&mut c, 300, 252);
    assert_eq!(
        c.settings.supersaw[0].envelope(Bank::Amp).sustain_percent,
        0
    );
    assert_eq!(c.settings.supersaw[0].envelope(Bank::Filter), filter);
    button(&mut c, 4, true);
    assert_eq!(c.saw_page[0], Bank::Filter);
    turn(&mut c, 5, 1.);
    assert_eq!(c.settings.supersaw[0], Patch::PRESETS[1].1);
    assert_eq!(c.settings.supersaw[1], Patch::INITIAL);
}

#[test]
fn guitar_pages_share_the_next_pick_and_recall_per_strip() {
    use crate::{
        guitar::Page::{Bend, Wave},
        instrument::Instrument,
    };
    use wavegraph_guitar::Params;
    let mut c = Controls::new();
    tap(&mut c, 16, 10);
    tap(&mut c, 80, 247);
    assert_eq!(c.instrument(0), Instrument::Guitar);
    assert_eq!(c.fifth_label(), c"PAGE");
    assert_eq!(c.guitar_page[0], Wave);
    assert_eq!(c.settings.guitar[0], Params::NINE_PM);
    turn(&mut c, 0, 2.);
    turn(&mut c, 1, -2.);
    turn(&mut c, 2, 1.);
    turn(&mut c, 3, 2.);
    let wave = c.settings.guitar[0];
    assert_eq!(
        [0, 1, 2, 3].map(|i| Wave.value(wave, i)),
        [2, 252, 115, 110]
    );
    assert_eq!(Wave.position(wave, 0), (14, 24));
    assert_eq!(Wave.position(wave, 1), (50, 200));

    button(&mut c, 4, true);
    assert_eq!(c.guitar_page[0], Bend);
    turn(&mut c, 2, 1.);
    let bend = c.settings.guitar[0];
    assert_eq!(
        [0, 1, 2, 3].map(|i| Bend.value(bend, i)),
        [252, 115, 136, 110]
    );
    tap(&mut c, 260, 137);
    assert_eq!(c.guitar_page[0], Wave);
    tap(&mut c, 380, 137);
    assert_eq!(c.guitar_page[0], Bend);
    turn(&mut c, 5, 1.);
    assert_eq!(c.settings.guitar[0], Params::NYLON);
    tap(&mut c, 100, 80);
    assert_eq!(c.settings.guitar[0], Params::BASS);
    assert_eq!(c.guitar_preset[0], 2);
    turn(&mut c, 3, -200.);
    assert_eq!(Bend.value(c.settings.guitar[0], 3), 1);
    turn(&mut c, 3, 200.);
    assert_eq!(Bend.value(c.settings.guitar[0], 3), 1000);
    tap(&mut c, 100, 80);
    assert_eq!(c.settings.guitar[0], Params::NINE_PM);
    assert_eq!(c.settings.guitar[1], Params::NINE_PM);
}

#[test]
fn guitar_captures_the_touched_knob_until_a_page_preset_or_strip_change() {
    use crate::instrument::Instrument;
    use wavegraph_guitar::Params;
    let mut c = Controls::new();
    c.assign(0, Instrument::Guitar);
    c.assign(1, Instrument::Guitar);
    finger(&mut c, 0, 182, 219);
    assert_eq!(c.settings.guitar[0], Params::NINE_PM);
    turn(&mut c, 0, 2.);
    finger(&mut c, 1, 414, 209);
    assert_eq!(c.settings.guitar[0].bend.delay_ms, 362);
    assert_eq!(c.settings.guitar[0].bend.depth, 2);
    button(&mut c, 6, true);
    finger(&mut c, 1, 414, 204);
    button(&mut c, 6, false);
    assert_eq!(c.settings.guitar[0].bend.delay_ms, 368);
    let edited = c.settings.guitar[0];
    button(&mut c, 4, true);
    finger(&mut c, 1, 414, 170);
    assert_eq!(c.settings.guitar[0], edited);
    finger(&mut c, 0, 298, 219);
    turn(&mut c, 5, 1.);
    finger(&mut c, 1, 298, 120);
    assert_eq!(c.settings.guitar[0], Params::NYLON);
    finger(&mut c, 0, 66, 219);
    turn(&mut c, 4, 1.);
    finger(&mut c, 1, 66, 120);
    assert_eq!(c.settings.guitar[0], Params::NYLON);
    assert_eq!(c.settings.guitar[1], Params::NINE_PM);
}

#[test]
fn articulation_during_step_record_preserves_the_chord_and_its_undo() {
    let mut c = Controls::new();
    blank_poly(&mut c, crate::instrument::Instrument::Poly);
    button(&mut c, 21, true);
    emit(&mut c, NOTE, 48, true, [0; 3], 0.5);
    button(&mut c, 11, true);
    turn(&mut c, 2, -3.);
    button(&mut c, 6, true);
    turn(&mut c, 1, -1.);
    button(&mut c, 6, false);
    button(&mut c, 12, true);
    emit(&mut c, NOTE, 55, true, [0; 3], 0.5);
    emit(&mut c, NOTE, 55, false, [0; 3], 0.);
    emit(&mut c, NOTE, 48, false, [0; 3], 0.);
    assert_eq!(c.patterns.cursor(0), 1);
    let hit = c.patterns.cell(0, 0, 0).expect("articulated chord");
    assert_eq!((hit.gate, hit.slide), (5, true));
    assert_eq!(
        pitches(&c, 0),
        [Some((48, 113)), Some((55, 64)), None, None, None, None]
    );
    button(&mut c, 13, true);
    assert!(c.patterns.cell(0, 0, 0).is_none());
}

#[test]
fn only_user_gestures_request_session_changes() {
    #[derive(Default)]
    struct Session {
        play: Option<bool>,
        tempo: Option<f32>,
    }

    impl vibefm::ControlHost for Session {
        fn set_cv(&mut self, _: f32) {}
        fn set_gate(&mut self, _: bool) {}
        fn set_encoder(&mut self, _: vibefm::Encoder, _: f32, _: bool) {}

        fn request_play(&mut self, play: bool) -> bool {
            self.play = Some(play);
            true
        }

        fn request_tempo(&mut self, bpm: f32) {
            self.tempo = Some(bpm);
        }
    }

    let mut c = Controls::new();
    c.page = Page::Seq;
    let mut session = Session::default();
    let meters = crate::link::Meters::new();
    let mut event = Event {
        kind: BUTTON,
        id: vibefm::Button::PLAY.0,
        down: 1,
        midi: [0; 3],
        value: 0.0,
    };
    c.sdk_event(&mut session, &event, &meters);
    assert_eq!(session.play.take(), Some(true));
    assert!(!c.settings.transport.playing());

    event.kind = super::TRANSPORT;
    event.id = 0;
    c.sdk_event(&mut session, &event, &meters);
    assert!(c.settings.transport.playing());
    assert_eq!(session.play, None);
    event.id = 1;
    event.value = 124.25;
    c.sdk_event(&mut session, &event, &meters);
    assert_eq!(c.settings.transport.bpm, 124);
    assert_eq!(session.tempo, None);

    event.kind = ENCODER;
    event.id = 3;
    event.down = 0;
    event.value = 1.0;
    c.sdk_event(&mut session, &event, &meters);
    assert_eq!(session.tempo, Some(125.0));

    // Live keys release immediately, even if the DAW keeps playing.
    emit(&mut c, NOTE, 60, true, [0; 3], 1.);
    assert_eq!(c.live_note(), Some((60, 127)));
    c.patterns.recording = true;
    let run = c.settings.transport.generation;
    event.kind = BUTTON;
    event.id = vibefm::Button::STOP.0;
    event.value = 0.0;
    event.down = 1;
    c.sdk_event(&mut session, &event, &meters);
    assert_eq!(session.play.take(), Some(false));
    assert_eq!(c.live_note(), None);
    assert_eq!(c.settings.transport.generation, run);
    assert!(c.settings.transport.playing());
    assert!(c.patterns.recording);

    event.kind = super::TRANSPORT;
    event.id = 0;
    event.down = 0;
    c.sdk_event(&mut session, &event, &meters);
    assert!(!c.settings.transport.playing());
    assert!(!c.patterns.recording);
    assert_eq!(session.play, None);
}

#[test]
fn strip_controls_do_not_leak_drag_edits_across_channels_or_replace_step_tools() {
    use crate::performance::Bank;
    let mut c = Controls::new();
    button(&mut c, 13, true);
    assert!(c.page == Page::Perform(Bank::Send));
    finger(&mut c, 0, 60, 202);
    assert_eq!(c.settings.performance.get(0, Bank::Send).values[0], 128);
    turn(&mut c, 4, 1.);
    finger(&mut c, 1, 60, 225);
    assert_eq!(c.settings.performance.get(1, Bank::Send).values[0], 0);
    tap(&mut c, 135, 85);
    assert!(c.page == Page::Perform(Bank::Echo));
    turn(&mut c, 1, 2.);
    assert_eq!(c.settings.performance.get(0, Bank::Echo).values[1], 45);
    tap(&mut c, 300, 116);
    assert_eq!(c.settings.performance.solo, Some(1));
    button(&mut c, 2, true);
    assert_eq!(c.settings.performance.solo, None);
    button(&mut c, 15, true);
    for id in 11..=13 {
        button(&mut c, id, true);
        assert!(c.page == Page::Seq);
    }
}

#[test]
fn scope_editor_and_envelope_shortcuts_follow_the_selected_voice() {
    use crate::{instrument::Instrument, synth::Page as Synth};
    let mut c = Controls::new();
    let parked = c.settings.bass[1].program;
    tap(&mut c, 340, 225);
    assert!(c.page == Page::Contours);
    tap(&mut c, 180, 202);
    assert_eq!(c.settings.bass[0].program.midi_value(Parameter::Decay), 127);
    assert!(c.settings.bass[1].program == parked);
    tap(&mut c, 330, 88);
    assert!(c.page == Page::Sound);
    c.assign(0, Instrument::Supersaw);
    button(&mut c, 11, true);
    assert_eq!(c.saw_page[0], Synth::Amp);
    button(&mut c, 11, true);
    assert_eq!(c.saw_page[0], Synth::Filter);
}

#[test]
fn latched_arp_remembers_its_midi_source_after_key_up() {
    let mut c = Controls::new();
    button(&mut c, 12, true);
    button(&mut c, 4, true);
    button(&mut c, 12, true);
    emit(&mut c, NOTE, 60, true, [3, 2, 0], 1.);
    emit(&mut c, NOTE, 60, false, [3, 2, 0], 0.);
    let before = c.settings.performance.reset[0];
    emit(&mut c, MIDI, 0, false, [0xb4, 123, 0], 0.);
    assert_eq!(c.settings.performance.reset[0], before);
    emit(&mut c, MIDI, 0, false, [0xb3, 123, 0], 0.);
    assert_ne!(c.settings.performance.reset[0], before);
}

#[test]
fn guitar_compressor_switch_follows_the_strip_and_leaves_drive_independent() {
    use crate::{instrument::Instrument, performance::Bank};
    let mut c = Controls::new();
    c.assign(0, Instrument::Guitar);
    button(&mut c, 13, true);
    assert!(c.settings.performance.guitar_comp[0]);
    tap(&mut c, 175, 115);
    assert_eq!(
        c.settings.performance.guitar_comp,
        [false, true, true, true]
    );
    tap(&mut c, 340, 49);
    button(&mut c, 4, true);
    assert!(c.settings.performance.get(0, Bank::Drive).on);
    assert!(!c.settings.performance.guitar_comp[0]);
}
