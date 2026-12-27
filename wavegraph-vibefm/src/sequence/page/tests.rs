use super::*;

fn blank(page: &mut PatternPage, ch: usize) {
    page.tool(ch, Tool::New);
    page.tool(ch, Tool::New);
}

fn hit(page: &mut PatternPage, ch: usize, at: u8, number: u8, velocity: u8) {
    page.enter(ch, Note { number, velocity }, 0, Some(at));
}

#[test]
fn ramp_weights_elapsed_steps_and_duplicate_copies_all_six_lanes() {
    let mut p = PatternPage::default();
    blank(&mut p, 3);
    for (step, v) in [(0, 125), (3, 77), (4, 20), (8, 5)] {
        hit(&mut p, 3, step, 36, v);
    }
    p.enter(
        3,
        Note {
            number: 38,
            velocity: 67,
        },
        1,
        Some(3),
    );
    p.turn_b(3, -1);
    p.tool(3, Tool::Ramp);
    let row = p.row(3, 0);
    assert_eq!(row[1], None);
    assert_eq!(row[3].expect("kick").note.velocity, 80);
    assert_eq!(row[4].expect("kick").note.velocity, 65);
    assert_eq!(p.cell(3, 3, 1).expect("snare").note.velocity, 67);
    let after_ramp = *p.pattern(3);
    p.tool(3, Tool::Duplicate);
    assert_eq!(p.cursor(3), 16);
    assert_eq!(p.row(3, 0), row);
    assert_eq!(p.cell(3, 3, 1), p.cell(3, 19, 1));
    p.tool(3, Tool::Undo);
    assert_eq!(p.pattern(3), &after_ramp);
}

#[test]
fn mix_paste_preserves_occupied_cells_truncates_at_the_edge_and_maps_voices() {
    let mut p = PatternPage::default();
    blank(&mut p, 2);
    for i in 0..4 {
        hit(&mut p, 2, i, 36, 75_u8.saturating_add(i));
    }
    p.turn_step(2, 3);
    p.tool(2, Tool::Mark);
    p.turn_step(2, -2);
    assert_eq!(p.span(2), Span::new(1, 3));
    p.tool(2, Tool::Copy);
    assert!(!p.can_paste(1));
    blank(&mut p, 3);
    p.enter(
        3,
        Note {
            number: 38,
            velocity: 119,
        },
        1,
        Some(14),
    );
    p.turn_step(3, 14);
    p.tool(3, Tool::Paste);
    let v = |step| p.cell(3, step, 1).map(|c| c.note.velocity);
    assert_eq!([v(14), v(15), v(16)], [Some(119), Some(77), None]);
    assert!(p.cell(3, 15, 0).is_none());
    assert_eq!(
        p.cell(3, 15, 1).expect("snare").note.number,
        drum_note(3, 1)
    );
    p.tool(3, Tool::Undo);
    assert!(p.cell(3, 15, 1).is_none());
    assert_eq!(p.cell(3, 14, 1).expect("snare").note.velocity, 119);
}

#[test]
fn melodic_tracks_share_articulation_on_the_clipboard_but_keep_independent_edits() {
    let mut p = PatternPage::default();
    blank(&mut p, 0);
    hit(&mut p, 0, 0, 46, 124);
    p.gate(0, -2);
    p.tool(0, Tool::Slide);
    let copied = p.cell(0, 0, 0).expect("source");
    p.tool(0, Tool::Copy);
    p.assign(0, Instrument::Mono);
    assert!(p.can_paste(0));
    assert!(!p.can_paste(2));
    blank(&mut p, 0);
    p.tool(0, Tool::Paste);
    assert_eq!(p.cell(0, 0, 0), Some(copied));
    p.transpose(0, 12);
    assert_eq!(p.pitch(0), 58);
    p.assign(0, Instrument::Poly);
    blank(&mut p, 0);
    p.tool(0, Tool::Paste);
    assert_eq!(p.cell(0, 0, 0), Some(copied));
    p.transpose(0, -12);
    p.assign(0, Instrument::Tb303);
    assert_eq!(p.cell(0, 0, 0), Some(copied));
    p.assign(0, Instrument::Mono);
    assert_eq!(p.pitch(0), 58);
    p.assign(0, Instrument::Poly);
    assert_eq!(p.pitch(0), 34);
}

#[test]
fn inactive_banks_are_initialized_once_and_reused_when_full() {
    let mut p = PatternPage::default();
    assert!(p.parked.iter().all(|banks| banks.is_empty()));
    for (ch, first) in Instrument::DEFAULTS.into_iter().enumerate() {
        for engine in Instrument::ALL {
            p.assign(ch, engine);
            p.select(ch, engine.tag());
            p.turn_length(ch, -1);
        }
        for engine in Instrument::ALL.into_iter().rev() {
            p.assign(ch, engine);
            assert_eq!(p.slot(ch), engine.tag());
            assert_ne!(p.phrase(ch), &Phrase::FACTORY);
            assert_eq!(p.parked[ch].len(), Instrument::ALL.len() - 1);
            assert!(p.parked(ch, engine).is_none());
        }
        p.assign(ch, first);
    }
}

#[test]
fn articulation_paste_keeps_pitch_gate_and_rests_and_transposition_preserves_intervals() {
    let mut p = PatternPage::default();
    blank(&mut p, 0);
    hit(&mut p, 0, 0, 48, 123);
    hit(&mut p, 0, 1, 49, 40);
    p.tool(0, Tool::Slide);
    p.tool(0, Tool::Copy);
    blank(&mut p, 1);
    hit(&mut p, 1, 0, 118, 72);
    hit(&mut p, 1, 2, 125, 111);
    p.gate(1, -3);
    p.invoke(1, Tool::Paste, true);
    let note = p.cell(1, 0, 0).expect("existing bass");
    assert!(note.slide && note.note.velocity >= 100);
    assert_eq!((note.note.number, note.gate), (118, 3));
    assert!(p.cell(1, 1, 0).is_none());
    assert_eq!(p.cell(1, 2, 0).expect("untouched bass").note.velocity, 111);

    p.transpose(1, 12);
    assert_eq!(p.pitch(1), 120);
    assert_eq!(p.cell(1, 2, 0).expect("limited").note.number, 127);
    p.tool(1, Tool::Undo);
    assert_eq!(p.cell(1, 0, 0), Some(note));
    p.tool(1, Tool::Reset);
    p.select(1, 1);
    p.tool(1, Tool::Reset);
    assert_eq!(p.confirm, Some(Tool::Reset));
    p.select(1, 0);
    assert_eq!(p.cell(1, 0, 0), Some(note));
}

#[test]
fn every_factory_bass_attack_and_slide_has_a_grid_representation() {
    let mut page = PatternPage::default();
    for ch in 0..2 {
        for slot in 0..SLOTS {
            page.select(ch, u8::try_from(slot).expect("slot"));
            let clip = Bank::ACID_RACK[ch].clip(slot).expect("clip");
            let mut attacks = [None; 128];
            let mut used = [false; 64];
            for e in clip.events {
                match e.message() {
                    MidiMessage::On(note) => {
                        assert_eq!(e.tick() % TICKS_PER_STEP, 0);
                        let index = e.tick() / TICKS_PER_STEP;
                        assert!(!core::mem::replace(&mut used[usize::from(index)], true));
                        let step = u8::try_from(index).expect("step");
                        assert_eq!(page.cell(ch, step, 0).expect("visible note").note, note);
                        assert!(
                            attacks[usize::from(note.number)]
                                .replace((e.tick(), step))
                                .is_none()
                        );
                    }
                    MidiMessage::Off(pitch) => {
                        let (at, step) =
                            attacks[usize::from(pitch)].take().expect("matching attack");
                        let ticks = e.tick().checked_sub(at).expect("ordered events");
                        assert!((1..=9).contains(&ticks));
                        let cell = page.cell(ch, step, 0).expect("visible note");
                        assert_eq!(cell.slide, ticks == 9);
                        assert_eq!(u16::from(cell.gate), ticks.min(8));
                    }
                    _ => {}
                }
            }
            assert_eq!(attacks, [None; 128]);
        }
    }
}

#[test]
fn clipboard_preserves_each_key_and_never_truncates_a_chord_for_a_smaller_engine() {
    let mut p = PatternPage::default();
    p.assign(0, Instrument::Poly);
    blank(&mut p, 0);
    p.toggle_notes(0);
    for (number, velocity) in [(0, 1), (7, 100), (24, 12), (33, 91), (72, 48), (126, 127)] {
        p.note_key(0, Note { number, velocity }, false);
    }
    p.toggle_notes(0);
    p.gate(0, -2);
    let source = p.current(0).expect("chord");
    p.tool(0, Tool::Copy);
    p.assign(1, Instrument::Mono);
    blank(&mut p, 1);
    assert!(!p.can_paste(1));
    p.tool(1, Tool::Paste);
    assert_eq!(p.status(1), "TOO MANY NOTES");
    assert!(p.current(1).is_none());
    for engine in [
        Instrument::Poly,
        Instrument::Hoover,
        Instrument::Guitar,
        Instrument::Supersaw,
    ] {
        p.assign(1, engine);
        blank(&mut p, 1);
        assert!(p.can_paste(1));
        p.tool(1, Tool::Paste);
        assert_eq!(p.current(1), Some(source));
    }
    p.tool(1, Tool::Duplicate);
    assert_eq!(p.current(1), Some(source));
    p.rotate(1, 1);
    assert!(p.current(1).is_none());
    p.turn_step(1, 1);
    assert_eq!(p.current(1), Some(source));
    p.transpose(1, 12);
    let moved = p.current(1).expect("transposed");
    assert_eq!(moved.gate, 4);
    assert_eq!(
        moved.voicing(),
        source.voicing().map(|n| n.map(|n| Note {
            number: n.number + 1,
            ..n
        }))
    );
    p.tool(1, Tool::Undo);
    assert_eq!(p.current(1), Some(source));
}

#[test]
fn literal_singletons_survive_add_drag_undo_and_crossing_midi_limits() {
    let mut p = PatternPage::default();
    p.assign(0, Instrument::Poly);
    blank(&mut p, 0);
    p.toggle_notes(0);
    p.note_key(
        0,
        Note {
            number: 127,
            velocity: 85,
        },
        false,
    );
    let single = p.pattern(0)[0];
    assert!(single.has_chord());
    p.touch_note(0, 1);
    assert!(p.drag(0, 19));
    p.release(0, u8::MAX);
    assert_eq!(
        p.target_note(0),
        Some(Note {
            number: 126,
            velocity: 107
        })
    );
    p.turn_b(0, 1);
    assert_eq!(p.pitch(0), 126);
    p.tool(0, Tool::Undo);
    assert_eq!(p.pattern(0)[0], single);
    p.turn_b(0, -7);
    assert_eq!(p.pitch(0), 120);
    p.tool(0, Tool::Undo);
    assert_eq!(p.pattern(0)[0], single);
}
