use super::{Reader, Settings, Snapshots, Writer};
use crate::{
    controls::{Controls, Event},
    rack::Rack,
};
use wavegraph_303::{FactoryPreset, Parameter, Program};

fn event(kind: u8, id: u8, value: f32) -> Event {
    Event {
        kind,
        id,
        down: 1,
        midi: [0; 3],
        value,
    }
}

fn send(c: &mut Controls, writer: &mut Writer<'_>, e: Event) {
    c.event(&e);
    writer.publish(c);
}

fn accept(reader: &mut Reader<'_>, last: &mut Settings, rack: &mut Rack) {
    let snapshot = reader.receive(rack).expect("fresh control publication");
    snapshot.apply(last, rack);
    *last = *snapshot;
    assert!(reader.receive(rack).is_none());
}

#[test]
fn poly_meter_tracks_non_priority_releases_and_rejects_stale_assignments() {
    use crate::instrument::Instrument::{Mono, Poly};
    let mut c = Controls::new();
    let mut rack = Rack::new(48_000.);
    let mut last = c.settings;
    let mut snapshots = Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();
    let meters = super::Meters::new();
    let mut update = |rack: &mut Rack, c: &Controls| {
        accept(&mut reader, &mut last, rack);
        let peaks = rack.render(&mut [0.; 128]);
        let assignments = c.patterns.assignments();
        meters.publish(rack, peaks, assignments);
        meters.poly_notes(0, assignments[0])
    };
    c.assign(0, Poly);
    for n in [0, 37, 41, 45, 48, 52, 55] {
        send(&mut c, &mut writer, event(9, n, 1.));
    }
    assert_eq!(update(&mut rack, &c), [55, 52, 48, 45, 41, 37].map(Some));
    send(&mut c, &mut writer, event(9, 45, 0.));
    assert_eq!(update(&mut rack, &c), [55, 52, 48, 41, 37, 0].map(Some));
    assert_eq!(rack.gate(0).map(|n| n.number), Some(55));

    c.assign(0, Mono);
    c.assign(0, Poly);
    assert_eq!(meters.poly_notes(0, c.patterns.assignments()[0]), [None; 6]);
    writer.publish(&c);
    assert_eq!(update(&mut rack, &c), [None; 6]);
    let mut audio = [1.; 128];
    rack.render(&mut audio);
    assert_eq!(audio, [0.; 128]);

    // Only the new attack after STOP survives a merged publication.
    send(&mut c, &mut writer, event(9, 60, 1.));
    send(&mut c, &mut writer, event(3, 22, 0.));
    send(&mut c, &mut writer, event(9, 65, 1.));
    assert_eq!(
        update(&mut rack, &c),
        [Some(65), None, None, None, None, None]
    );
}

#[test]
fn notes_and_record_audition_literal_keys_without_changing_an_implicit_clip() {
    use crate::{instrument::Instrument::Poly, poly::Chord};
    for button in [5, 21] {
        let mut c = Controls::new();
        let mut rack = Rack::new(48_000.);
        let mut last = c.settings;
        let mut snapshots = Snapshots::new();
        let (mut writer, mut reader) = snapshots.split();
        let meters = super::Meters::new();
        c.assign(0, Poly);
        c.settings.chord[0] = Chord::Major;
        for id in [5, button, 23] {
            send(&mut c, &mut writer, event(3, id, 0.));
        }
        accept(&mut reader, &mut last, &mut rack);
        let peaks = rack.render(&mut [0.; 128]);
        meters.publish(&rack, peaks, c.patterns.assignments());
        let implicit = rack.poly_notes(0);
        assert_eq!(implicit.iter().flatten().count(), 3);
        for level in [1., 0.] {
            for pitch in [60, 71] {
                c.event_at(&event(9, pitch, level), &meters);
                writer.publish(&c);
            }
            accept(&mut reader, &mut last, &mut rack);
            rack.render(&mut [0.; 128]);
            let expected = if level > 0. {
                [Some(71), Some(60), None, None, None, None]
            } else {
                implicit
            };
            assert_eq!(rack.poly_notes(0), expected);
            assert_eq!(last.chord[0], Chord::Major);
        }
    }
}

#[test]
fn six_voice_banks_ignore_parked_chord_shapes_and_stop_both_outputs_on_swap() {
    use crate::instrument::Instrument;
    for instrument in [Instrument::Guitar, Instrument::Hoover, Instrument::Supersaw] {
        six_key_swap(instrument);
    }
}

fn six_key_swap(instrument: crate::instrument::Instrument) {
    use crate::{instrument::Instrument::Poly, poly::Chord};
    let mut c = Controls::new();
    let mut rack = Rack::new(48_000.);
    let mut last = c.settings;
    let mut snapshots = Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();
    let meters = super::Meters::new();
    let mut update = |rack: &mut Rack, c: &Controls| {
        accept(&mut reader, &mut last, rack);
        let assignments = c.patterns.assignments();
        let peaks = rack.render(&mut [0.; 256]);
        meters.publish(rack, peaks, assignments);
        meters.poly_notes(0, assignments[0])
    };
    // Only the Polysynth uses its one-key chord memory.
    c.assign(0, Poly);
    c.settings.chord[0] = Chord::Major;
    c.assign(0, instrument);
    for n in [40, 49, 54, 62, 68, 73, 78] {
        send(&mut c, &mut writer, event(9, n, 1.));
    }
    assert_eq!(update(&mut rack, &c), [78, 73, 68, 62, 54, 49].map(Some));
    send(&mut c, &mut writer, event(9, 54, 0.));
    assert_eq!(update(&mut rack, &c), [78, 73, 68, 62, 49, 40].map(Some));
    c.assign(0, Poly);
    c.assign(0, instrument);
    writer.publish(&c);
    assert_eq!(update(&mut rack, &c), [None; 6]);
    let mut left = [1.; 512];
    let mut right = [1.; 512];
    rack.render_stereo_with_tap(&mut left, &mut right, 0, |_| {});
    assert_eq!(left, [0.; 512]);
    assert_eq!(right, [0.; 512]);
}

#[test]
fn mono_gate_lamp_follows_the_sounding_clip_and_ignores_old_assignments() {
    use crate::instrument::Instrument::{Mono, Tb303};
    use wavegraph_core::midi::Note;
    let mut c = Controls::new();
    let mut rack = Rack::new(48_000.);
    let mut last = c.settings;
    let mut snapshots = Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();
    let meters = super::Meters::new();
    c.assign(0, Mono);
    send(&mut c, &mut writer, event(3, 23, 0.));
    accept(&mut reader, &mut last, &mut rack);
    let update = |rack: &mut Rack, c: &Controls| {
        let peaks = rack.render(&mut [0.; 128]);
        let assignments = c.patterns.assignments();
        meters.publish(rack, peaks, assignments);
        meters.gate(0, assignments[0])
    };
    let clip = update(&mut rack, &c).expect("first step");
    rack.live_note(0, 79, 112, false);
    assert_eq!(
        update(&mut rack, &c),
        Some(Note {
            number: 79,
            velocity: 112
        })
    );
    rack.release(0, 79, false);
    assert_eq!(update(&mut rack, &c), Some(clip));
    c.assign(0, Tb303);
    c.assign(0, Mono);
    assert_eq!(meters.gate(0, c.patterns.assignments()[0]), None);
    writer.publish(&c);
    accept(&mut reader, &mut last, &mut rack);
    assert_eq!(update(&mut rack, &c), None);
}

#[test]
fn mono_edits_survive_a_switch_away_in_the_same_audio_block() {
    // Render in two passes so only one six-voice rack lives on the test stack.
    let mut blocks = [[0.; 256]; 24];
    let patch = render_swapped_mono(&mut blocks);
    check_mono_reference(&blocks, patch);
    assert!(blocks[23].iter().any(|v| *v != 0.));
}

fn render_swapped_mono(blocks: &mut [[f32; 256]]) -> crate::synth::Patch {
    use crate::{
        instrument::Instrument::{Mono, Tr808},
        synth::Page,
    };
    let mut c = Controls::new();
    let mut rack = Rack::new(48_000.);
    let mut last = c.settings;
    let mut snapshots = Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();
    c.assign(0, Mono);
    writer.publish(&c);
    accept(&mut reader, &mut last, &mut rack);
    c.settings.synth[0].select(Page::Tone, 2);
    c.settings.synth[0].set(Page::Tone, 0, 27);
    c.settings.synth[0].set(Page::Amp, 0, 14);
    c.settings.synth[0].set(Page::Filter, 2, 88);
    writer.publish(&c);
    c.assign(0, Tr808);
    writer.publish(&c);
    accept(&mut reader, &mut last, &mut rack);

    c.assign(0, Mono);
    send(&mut c, &mut writer, event(9, 60, 1.));
    accept(&mut reader, &mut last, &mut rack);
    for block in blocks {
        rack.render(block);
    }
    c.settings.synth[0]
}

fn check_mono_reference(blocks: &[[f32; 256]], patch: crate::synth::Patch) {
    let mut expected = Rack::new(48_000.);
    expected.assign(0, crate::instrument::Instrument::Mono, 0);
    expected.set_synth(0, patch);
    expected.live_note(0, 60, 127, false);
    let mut reference = [0.; 256];
    for actual in blocks {
        expected.render(&mut reference);
        assert_eq!(actual.map(f32::to_bits), reference.map(f32::to_bits));
    }
}

#[test]
fn rapid_round_trip_invalidates_only_the_changed_playhead() {
    use crate::instrument::Instrument::{Tb303, Tr808};
    let mut c = Controls::new();
    let mut rack = Rack::new(48_000.0);
    let mut last = c.settings;
    let mut snapshots = Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();
    let meters = super::Meters::new();
    send(&mut c, &mut writer, event(3, 23, 0.0));
    accept(&mut reader, &mut last, &mut rack);
    let peaks = rack.render(&mut [0.0; 256]);
    meters.publish(&rack, peaks, c.patterns.assignments());
    let head =
        |c: &Controls, ch| meters.position(ch, c.settings.transport, c.patterns.assignments()[ch]);
    assert_eq!(head(&c, 0), Some((0, 0)));
    c.assign(0, Tr808);
    writer.publish(&c);
    c.assign(0, Tb303);
    writer.publish(&c);
    assert_eq!(head(&c, 0), None);
    assert_eq!(head(&c, 1), Some((0, 0)));
    accept(&mut reader, &mut last, &mut rack);
    for _ in 0..60 {
        rack.render(&mut [0.; 256]);
    }
    meters.publish(&rack, [0; 4], c.patterns.assignments());
    assert_eq!(head(&c, 1), Some((0, 2)));
    assert_eq!(head(&c, 0), head(&c, 1));
}

#[test]
fn coalesced_swaps_apply_the_latest_controls_even_after_leaving_an_engine() {
    use crate::instrument::Instrument::{Tb303, Tr808};
    let mut c = Controls::new();
    let mut rack = Rack::new(48_000.0);
    let mut last = c.settings;
    let mut snapshots = Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();
    c.assign(0, Tr808);
    writer.publish(&c);
    accept(&mut reader, &mut last, &mut rack);
    c.settings.kits[0].levels[0] = 0;
    writer.publish(&c);
    c.assign(0, Tb303);
    writer.publish(&c);
    accept(&mut reader, &mut last, &mut rack);
    c.settings.bass[0].set(Parameter::Cutoff, 127);
    writer.publish(&c);
    c.assign(0, Tr808);
    writer.publish(&c);
    accept(&mut reader, &mut last, &mut rack);
    rack.live_note(0, 36, 127, false);
    assert_eq!(rack.render(&mut [0.; 256])[0], 0);
    c.assign(0, Tb303);
    writer.publish(&c);
    accept(&mut reader, &mut last, &mut rack);
    assert_eq!(rack.program(0), &c.settings.bass[0].program);
}

#[test]
fn stop_then_strike_and_stop_then_play_both_survive_coalescing() {
    let mut c = Controls::new();
    let mut rack = Rack::new(48_000.0);
    let mut last = c.settings;
    let mut snapshots = Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();
    let mut block = [0.0; 256];
    send(&mut c, &mut writer, event(3, 23, 0.0));
    accept(&mut reader, &mut last, &mut rack);
    rack.render(&mut block);
    assert_eq!(rack.sequence.position(0), Some((0, 0)));

    send(&mut c, &mut writer, event(3, 22, 0.0));
    send(&mut c, &mut writer, event(9, 50, 1.0));
    accept(&mut reader, &mut last, &mut rack);
    let peaks = rack.render(&mut block);
    assert_eq!(rack.sequence.position(0), None);
    assert!(peaks[0] > 0);
    assert_eq!(peaks[1..], [0; 3]);

    send(&mut c, &mut writer, event(3, 23, 0.0));
    accept(&mut reader, &mut last, &mut rack);
    for _ in 0..32 {
        rack.render(&mut block);
    }
    assert!(rack.sequence.position(0).is_some_and(|(_, step)| step > 0));

    send(&mut c, &mut writer, event(3, 22, 0.0));
    send(&mut c, &mut writer, event(3, 23, 0.0));
    accept(&mut reader, &mut last, &mut rack);
    rack.render(&mut block);
    assert_eq!(rack.sequence.position(0), Some((0, 0)));
}

#[test]
fn simultaneous_drums_survive_and_stop_discards_only_prior_strikes() {
    let mut c = Controls::new();
    let mut rack = Rack::new(48_000.0);
    let mut last = c.settings;
    let mut snapshots = Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();
    send(&mut c, &mut writer, event(4, 4, 3.0)); // encoder A, 909
    send(&mut c, &mut writer, event(9, 36, 1.0)); // kick
    send(&mut c, &mut writer, event(9, 38, 1.0)); // snare
    accept(&mut reader, &mut last, &mut rack);
    assert_eq!(rack.active_drums()[3] & 3, 3);

    send(&mut c, &mut writer, event(9, 36, 1.0));
    send(&mut c, &mut writer, event(3, 22, 0.0));
    send(&mut c, &mut writer, event(9, 38, 1.0));
    accept(&mut reader, &mut last, &mut rack);
    assert_eq!(rack.active_drums()[3] & 3, 2);
}

#[test]
fn a_recalled_preset_replaces_earlier_edits_and_keeps_later_edits() {
    let mut c = Controls::new();
    let mut rack = Rack::new(48_000.0);
    let mut last = c.settings;
    let mut snapshots = Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();

    send(&mut c, &mut writer, event(3, 23, 0.0));
    accept(&mut reader, &mut last, &mut rack);
    rack.render(&mut [0.0; 1]);
    assert_ne!(rack.automation(0)[Parameter::Cutoff as usize], u8::MAX);
    c.settings.bass[0].set(Parameter::Cutoff, 127);
    writer.publish(&c);
    c.settings.bass[0].recall(1);
    writer.publish(&c);
    c.settings.bass[0].set(Parameter::Resonance, 9);
    writer.publish(&c);
    accept(&mut reader, &mut last, &mut rack);

    let mut expected = Program::from(FactoryPreset::ALL[1]);
    assert!(expected.set(Parameter::Resonance.message(9)));
    assert_eq!(rack.program(0), &expected);
    assert_eq!(rack.automation(0)[Parameter::Cutoff as usize], u8::MAX);
    // The following automated cutoff write must still respect the edit
    // delivered before recall. It landed on the same audio block as the recall.
    for _ in 0..90 {
        rack.render(&mut [0.0; 256]);
    }
    assert_eq!(rack.automation(0)[Parameter::Cutoff as usize], u8::MAX);
}

#[test]
fn midi_all_sound_off_silences_the_last_live_voice_at_the_block_boundary() {
    let mut c = Controls::new();
    let mut rack = Rack::new(48_000.0);
    let mut last = c.settings;
    let mut snapshots = Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();
    let mut block = [0.0; 256];
    let mut strike = event(9, 48, 1.0);
    strike.midi = [3, 2, 0];
    send(&mut c, &mut writer, strike);
    accept(&mut reader, &mut last, &mut rack);
    assert!(rack.render(&mut block)[0] > 0);
    let mut silence = event(5, 0, 0.0);
    silence.midi = [0xb3, 120, 0];
    send(&mut c, &mut writer, silence);
    accept(&mut reader, &mut last, &mut rack);
    rack.render(&mut block);
    assert!(block.iter().all(|v| *v == 0.0));
}

#[test]
fn coalesced_writes_keep_edits_to_a_slot_that_was_switched_away_from() {
    use crate::sequence::page::Tool;
    let mut c = Controls::new();
    let mut rack = Rack::new(48_000.);
    let mut last = c.settings;
    let mut snapshots = Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();

    // Clear a track, change slots and add another edit before the audio
    // thread ever sees the first one. Two publishes can reuse a stale slot.
    c.patterns.tool(0, Tool::New);
    c.patterns.tool(0, Tool::New);
    writer.publish(&c);
    c.patterns.select(0, 1);
    writer.publish(&c);
    c.patterns.tool(0, Tool::Clear);
    writer.publish(&c);
    accept(&mut reader, &mut last, &mut rack);
    c.patterns.select(0, 0);
    send(&mut c, &mut writer, event(3, 23, 0.));
    accept(&mut reader, &mut last, &mut rack);
    let levels = rack.render(&mut [0.; 256]);
    assert_eq!(levels[0], 0);
    assert!(levels[3] > 0);
    c.patterns.tool(0, Tool::Restore);
    send(&mut c, &mut writer, event(3, 22, 0.));
    send(&mut c, &mut writer, event(3, 23, 0.));
    accept(&mut reader, &mut last, &mut rack);
    assert!(rack.render(&mut [0.; 256])[0] > 0);
}
