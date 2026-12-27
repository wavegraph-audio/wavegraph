extern crate alloc;

use super::*;
use crate::{
    controls::{Controls, Event},
    link::Settings,
    rack::Rack,
};
use alloc::vec::Vec;

#[derive(Default)]
struct Probe {
    first_frame: usize,
    midi: Vec<(usize, [u8; 3])>,
    gate: bool,
    volts: f32,
    full: bool,
}

impl Port for Probe {
    fn midi(&mut self, frame: usize, bytes: [u8; 3]) -> bool {
        if self.full {
            return false;
        }
        self.midi
            .push((self.first_frame.saturating_add(frame), bytes));
        true
    }
    fn pitch(&mut self, volts: f32) {
        self.volts = volts;
    }
    fn gate(&mut self, high: bool) {
        self.gate = high;
    }
}

fn input(c: &mut Controls, kind: u8, id: u8, down: bool, value: f32) {
    c.event(&Event {
        kind,
        id,
        down: u8::from(down),
        value,
        midi: [0; 3],
    });
}

fn accept(c: &Controls, last: &mut Settings, rack: &mut Rack<Probe>) {
    c.settings.apply(last, rack);
    *last = c.settings;
}

#[test]
fn poly_out_mirrors_only_the_newest_root_and_ignores_voicing_changes() {
    use crate::{instrument::Instrument, poly::Chord};
    let mut c = Controls::new();
    let mut last = c.settings;
    let mut rack = Rack::with_port(48_000., Probe::default());
    c.assign(0, Instrument::Poly);
    rack.assign(0, Instrument::Poly, 0);
    input(&mut c, 3, 0, true, 0.);
    for n in [48, 55, 60] {
        input(&mut c, 9, n, true, 1.);
    }
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 128]);
    assert_eq!(rack.output.port.volts.to_bits(), 2.0f32.to_bits());
    assert!(rack.output.port.gate);
    input(&mut c, 9, 55, false, 0.);
    c.settings.chord[0] = Chord::Minor11;
    accept(&c, &mut last, &mut rack);
    assert_eq!(rack.poly_notes(0), [60, 63, 67, 70, 74, 77].map(Some));
    assert_eq!(rack.output.port.midi, [(0, [0x90, 60, 127])]);

    input(&mut c, 9, 60, false, 0.);
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 128]);
    assert!(rack.output.port.gate);
    assert_eq!(rack.output.port.volts.to_bits(), 1.0f32.to_bits());
    input(&mut c, 9, 48, false, 0.);
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 128]);
    assert!(!rack.output.port.gate);
    assert_eq!(
        rack.output.port.midi,
        [
            (0, [0x90, 60, 127]),
            (0, [0x90, 48, 127]),
            (0, [0x80, 60, 64]),
            (0, [0x80, 48, 64]),
        ]
    );
}

#[test]
fn mono_output_shares_legato_gate_and_cuts_on_switch_to_303() {
    use crate::instrument::Instrument;
    let mut rack = Rack::with_port(48_000., Probe::default());
    rack.assign(3, Instrument::Mono, 0);
    rack.live_note(3, 48, 107, false);
    let mut route = DISCONNECTED;
    route.bind(Some(BASS_TRACKS[3]));
    rack.attach(route);
    rack.render(&mut [0.; 128]);
    assert!(rack.output.port.gate);
    assert_eq!(rack.output.port.volts.to_bits(), 1.0f32.to_bits());
    rack.live_note(3, 60, 90, true);
    rack.render(&mut [0.; 128]);
    assert!(rack.output.port.gate);
    assert_eq!(rack.output.port.volts.to_bits(), 2.0f32.to_bits());
    rack.assign(3, Instrument::Tb303, 0);
    rack.render(&mut [0.; 128]);
    assert!(!rack.output.port.gate);
    assert_eq!(rack.output.route.source(), None);
    assert_eq!(
        rack.output.port.midi,
        [
            (0, [0x90, 48, 107]),
            (0, [0x90, 60, 90]),
            (0, [0x80, 48, 64]),
            (0, [0x80, 60, 64]),
        ]
    );
}

#[test]
fn swapping_the_external_bass_on_any_strip_releases_only_its_own_route() {
    use crate::instrument::Instrument;
    for (ch, source) in BASS_TRACKS.into_iter().enumerate() {
        let mut rack = Rack::with_port(48_000., Probe::default());
        rack.assign(ch, Instrument::Tb303, 0);
        rack.live_note(ch, 60, 97, false);
        let mut route = DISCONNECTED;
        route.bind(Some(source));
        rack.attach(route);
        rack.render(&mut [0.; 128]);
        assert!(rack.output.port.gate);
        assert_eq!(rack.output.port.midi, [(0, [0x90, 60, 97])]);

        // Reject an invalid bank slot before detaching a live note.
        rack.assign(ch, Instrument::Tr909, u8::MAX);
        assert_eq!(rack.sequence.instrument(ch), Instrument::Tb303);
        assert_eq!(rack.output.route.source(), Some(source));

        let other = ch ^ 1;
        rack.assign(other, Instrument::Tb303, 0);
        rack.live_note(other, 60, 112, false);
        rack.assign(other, Instrument::Tr808, 0);
        rack.render(&mut [0.; 128]);
        assert_eq!(rack.output.route.source(), Some(source));
        assert!(rack.output.port.gate);
        assert_eq!(rack.output.port.midi.len(), 1);

        rack.assign(ch, Instrument::Tr909, 0);
        rack.live_note(ch, 36, 110, false);
        rack.render(&mut [0.; 128]);
        assert_eq!(rack.output.route.source(), None);
        assert!(!rack.output.port.gate);
        assert_eq!(
            rack.output.port.midi,
            [(0, [0x90, 60, 97]), (0, [0x80, 60, 64])]
        );
        rack.assign(ch, Instrument::Tb303, 0);
        rack.attach(route);
        rack.render(&mut [0.; 128]);
        assert_eq!(rack.output.port.midi.len(), 2);
        assert!(!rack.output.port.gate);
    }
}

#[test]
fn round_trip_on_strip_four_drops_the_previous_assignment_before_reattaching() {
    let mut c = Controls::new();
    let mut last = c.settings;
    let mut rack = Rack::with_port(48_000., Probe::default());
    let mut snapshots = crate::link::Snapshots::new();
    let (mut writer, mut reader) = snapshots.split();
    let mut block = |rack: &mut Rack<Probe>| {
        let next = reader.receive(rack).expect("pending event");
        next.apply(&last, rack);
        last = *next;
        rack.render(&mut [0.; 128]);
    };
    let choose = |c: &mut Controls, delta| {
        input(c, 3, 6, true, 0.); // Hold SHIFT and turn A.
        input(c, 4, 4, false, delta);
        input(c, 3, 6, false, 0.);
    };
    input(&mut c, 4, 4, false, 3.);
    choose(&mut c, -2.);
    input(&mut c, 3, 0, true, 0.);
    input(&mut c, 9, 48, true, 1.);
    writer.publish(&c);
    block(&mut rack);
    assert_eq!(rack.output.route.source(), Some(BASS_TRACKS[3]));
    assert!(rack.output.port.gate);

    // The consumer misses the intermediate 808. The replacement 303
    // must still start with a fresh attack and a low gate boundary.
    choose(&mut c, 1.);
    writer.publish(&c);
    choose(&mut c, -1.);
    input(&mut c, 3, 0, true, 0.);
    input(&mut c, 9, 50, true, 1.);
    writer.publish(&c);
    block(&mut rack);
    assert_eq!(rack.output.route.source(), Some(BASS_TRACKS[3]));
    assert!(!rack.output.port.gate);
    input(&mut c, 9, 48, false, 0.);
    writer.publish(&c);
    block(&mut rack);
    assert!(rack.output.port.gate);
    assert_eq!(
        rack.output.port.midi,
        [
            (0, [0x90, 48, 127]),
            (0, [0x80, 48, 64]),
            (0, [0x90, 50, 127])
        ]
    );
}

#[test]
fn live_keys_share_one_gate_across_a_slide_and_drop_it_outside_cv_range() {
    let mut c = Controls::new();
    let mut last = c.settings;
    let mut rack = Rack::with_port(48_000., Probe::default());
    input(&mut c, 9, 36, true, 1.);
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 32]);
    assert!(rack.output.port.midi.is_empty());
    input(&mut c, 3, 0, true, 0.); // F1 while C2 is already held.
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 32]);
    assert!(rack.output.port.gate);
    assert_eq!(rack.output.port.volts.to_bits(), 0.0f32.to_bits());
    input(&mut c, 9, 48, true, 0.5);
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 32]);
    assert!(rack.output.port.gate);
    assert_eq!(rack.output.port.volts.to_bits(), 1.0f32.to_bits());
    assert_eq!(
        rack.output.port.midi,
        [
            (0, [0x90, 36, 127]),
            (0, [0x90, 48, 64]),
            (0, [0x80, 36, 64])
        ]
    );
    input(&mut c, 9, 97, true, 1.);
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 32]);
    assert!(!rack.output.port.gate);
    assert_eq!(rack.output.port.volts.to_bits(), 1.0f32.to_bits());
    assert_eq!(rack.output.port.midi[3].1, [0x90, 97, 127]);
    input(&mut c, 9, 97, false, 0.);
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 32]);
    assert!(rack.output.port.gate);
    input(&mut c, 3, 22, true, 0.); // STOP also silences live keys while stopped.
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 32]);
    assert!(!rack.output.port.gate);
    assert_eq!(
        rack.output.port.midi.last().expect("release").1,
        [0x80, 48, 64]
    );
}

fn performance(blocks: &[usize], browse_drums: bool, track: usize) -> Vec<(usize, [u8; 3])> {
    let mut c = Controls::new();
    let mut rack = Rack::with_port(48_000., Probe::default());
    let mut last = c.settings;
    if track == 1 {
        input(&mut c, 4, 4, false, 1.);
    }
    input(&mut c, 3, 0, true, 0.);
    input(&mut c, 3, 23, true, 0.); // PLAY
    accept(&c, &mut last, &mut rack);
    let mut block = [0.; 256];
    let mut sizes = blocks.iter().cycle();
    for end in [12_345usize, 96_000] {
        while rack.output.port.first_frame < end {
            let pos = rack.output.port.first_frame;
            let n = (*sizes.next().expect("nonempty callback sizes")).min(end.saturating_sub(pos));
            rack.render(&mut block[..n]);
            rack.output.port.first_frame = pos.saturating_add(n);
        }
        if browse_drums && end == 12_345 {
            input(&mut c, 4, 4, false, 3.); // Encoder A selects the 909.
            input(&mut c, 4, 1, false, 7.); // Change snare decay and strike the drum.
            input(&mut c, 9, 38, true, 1.);
            accept(&c, &mut last, &mut rack);
        }
    }
    input(&mut c, 3, 22, true, 0.);
    accept(&c, &mut last, &mut rack);
    rack.render(&mut block);
    assert!(!rack.output.port.gate);
    rack.output.port.midi
}

#[test]
fn both_factory_bass_lines_keep_their_frame_offsets_while_editing_the_909() {
    let first = performance(&[128], false, 0);
    let second = performance(&[128], false, 1);
    for line in [&first, &second] {
        assert!(line.iter().any(|(frame, _)| *frame > 12_345));
        assert!(line.windows(2).any(|pair| {
            let [(on, new), (off, old)] = pair else {
                return false;
            };
            on == off && new[0] == 0x90 && old[0] == 0x80 && new[1] != old[1]
        }));
        let mut held = [false; 128];
        for &(_, [status, pitch, _]) in line {
            let note = &mut held[usize::from(pitch)];
            assert_ne!(*note, status == 0x90);
            *note = status == 0x90;
        }
        assert!(!held.contains(&true));
    }
    assert_ne!(first, second);
    assert!(first.iter().any(|(frame, _)| frame % 128 != 0));
    assert_eq!(
        first,
        performance(&[1, 251, 37, 250, 64, 256, 128], true, 0)
    );
    assert_eq!(second, performance(&[47, 128, 256], true, 1));
}

#[test]
fn coalesced_detach_and_reattach_give_a_held_note_a_low_gate_boundary() {
    let mut c = Controls::new();
    let mut last = c.settings;
    let mut rack = Rack::with_port(48_000., Probe::default());
    input(&mut c, 3, 0, true, 0.);
    input(&mut c, 9, 96, true, 1.);
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 19]);
    assert!(rack.output.port.gate);
    assert_eq!(rack.output.port.volts.to_bits(), 5.0f32.to_bits());
    input(&mut c, 3, 0, true, 0.);
    input(&mut c, 3, 0, true, 0.);
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 19]);
    assert!(!rack.output.port.gate);
    assert_eq!(
        rack.output.port.midi,
        [
            (0, [0x90, 96, 127]),
            (0, [0x80, 96, 64]),
            (0, [0x90, 96, 127])
        ]
    );
    rack.render(&mut [0.; 19]);
    assert!(rack.output.port.gate);
}

#[test]
fn releasing_a_live_override_restores_the_clip_and_rebinding_transfers_ownership() {
    let mut c = Controls::new();
    let mut last = c.settings;
    let mut rack = Rack::with_port(48_000., Probe::default());
    input(&mut c, 3, 0, true, 0.);
    input(&mut c, 3, 23, true, 0.);
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 128]);
    let (_, factory) = rack.output.port.midi[0];
    input(&mut c, 9, 79, true, 1.);
    accept(&c, &mut last, &mut rack);
    assert_eq!(
        rack.output.port.midi[1..],
        [(0, [0x80, factory[1], 64]), (0, [0x90, 79, 127])]
    );
    input(&mut c, 9, 79, false, 0.);
    accept(&c, &mut last, &mut rack);
    assert_eq!(
        rack.output.port.midi[3..],
        [(0, factory), (0, [0x80, 79, 64])]
    );
    input(&mut c, 4, 4, false, 1.);
    input(&mut c, 9, 60, true, 0.5);
    accept(&c, &mut last, &mut rack);
    assert_eq!(rack.output.port.midi.len(), 5);
    input(&mut c, 3, 0, true, 0.);
    accept(&c, &mut last, &mut rack);
    assert_eq!(
        rack.output.port.midi[5..],
        [(0, [0x80, factory[1], 64]), (0, [0x90, 60, 64])]
    );
}

#[test]
fn a_full_midi_queue_cannot_strand_a_note_after_disconnect() {
    let mut output = Output::new(Probe::default());
    let track = BASS_TRACKS[0];
    output.route.bind(Some(track));
    output.send(
        track,
        0,
        NoteChange::Play {
            note: Note {
                number: 48,
                velocity: 90,
            },
            slide: false,
        },
    );
    output.finish_block(127);
    output.port.full = true;
    output.disconnect();
    output.finish_block(127);
    assert!(!output.port.gate);
    output.port.full = false;
    output.finish_block(63);
    assert_eq!(
        output.port.midi,
        [(0, [0x90, 48, 90]), (63, [0xb0, 123, 0])]
    );
}

#[test]
fn live_arp_preserves_frame_offsets_across_uneven_blocks_and_releases_latch() {
    let mut c = Controls::new();
    let mut last = c.settings;
    let mut rack = Rack::with_port(3200., Probe::default());
    c.settings.transport.bpm = 120;
    input(&mut c, 3, 0, true, 0.);
    input(&mut c, 3, 12, true, 0.);
    input(&mut c, 3, 4, true, 0.);
    input(&mut c, 3, 12, true, 0.);
    for pitch in [60, 64] {
        input(&mut c, 9, pitch, true, 1.);
    }
    accept(&c, &mut last, &mut rack);
    // At 3200 Hz a sixteenth lasts 400 frames. A 60% gate releases
    // before frame 240 even when the host ends a block on that edge.
    for (start, count) in [(0, 239), (239, 1), (240, 159), (399, 1), (400, 1)] {
        rack.output.port.first_frame = start;
        rack.render(&mut [0.; 239][..count]);
    }
    for pitch in [60, 64] {
        input(&mut c, 9, pitch, false, 0.);
    }
    rack.output.port.first_frame = 401;
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 400]);
    assert_eq!(
        rack.output.port.midi,
        [
            (0, [0x90, 60, 127]),
            (240, [0x80, 60, 64]),
            (400, [0x90, 64, 127]),
            (640, [0x80, 64, 64]),
            (800, [0x90, 60, 127]),
        ]
    );
    rack.output.port.first_frame = 801;
    input(&mut c, 3, 12, true, 0.);
    accept(&c, &mut last, &mut rack);
    rack.render(&mut [0.; 512]);
    assert_eq!(rack.output.port.midi.last(), Some(&(801, [0x80, 60, 64])));
    assert!(!rack.output.port.gate);
}
