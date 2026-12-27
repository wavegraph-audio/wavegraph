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
