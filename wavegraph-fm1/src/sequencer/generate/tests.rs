use super::*;
use crate::{
    instrument::{Message, Note, Track},
    panel::Navigation,
    sequencer::{PatternPlayer, Transport, pattern::Slot},
};
use wavegraph_303::Message as BassMessage;
use wavegraph_dsp::midi::MidiMessage;

fn base(part: Part) -> Address {
    Address {
        house_m7: false,
        channel: Channel::One,
        part,
        slot: Slot::FIRST,
        bar: 0,
        step: 0,
    }
}

fn address(at: Address, index: u8) -> Address {
    Address {
        bar: index / 16,
        step: index % 16,
        ..at
    }
}

fn roll(edits: &Edits, at: Address, options: Options, seed: u32) {
    let clip = at.slot.clip(at.part, at.channel);
    let mut job = Roll::new(options, seed, at, clip, edits);
    assert_eq!(job.bars(), clip.bars);
    assert!(!job.keep);
    for n in 1..=clip.bars * 16 {
        assert_eq!(job.advance(edits), n == clip.bars * 16);
    }
}

#[test]
fn generator_controls_retain_the_bank_and_only_offer_settings_the_part_uses() {
    use crate::sequencer::{SeqPage, Sequencer};

    let mut seq = Sequencer::INITIAL;
    seq.toggle_page();
    seq.choose(Part::Bass, Slot::KEYS[3].1);
    seq.turn(-1, 0);
    assert_eq!(seq.page, Some(SeqPage::Pattern));
    seq.open_generator();
    seq.turn(1, 0);
    assert_eq!(seq.page, Some(SeqPage::Generate));
    assert_eq!(seq.slot(Channel::One, Part::Bass), Slot::KEYS[3].1);
    let opts = &mut seq.generator;
    assert_eq!(opts.mode.name(Part::Bass), "IN KEY");
    opts.turn(Part::Bass, [1, -3, -1, 1]);
    assert_eq!(
        (opts.mode, opts.root_name(), opts.scale_name(), opts.density),
        (Mode::Approach, "B", "HARM MIN", 70)
    );
    opts.set_root(66);
    assert!(opts.is_root(54));
    opts.turn(Part::Bass, [1, 0, 0, 1]);
    assert_eq!((opts.mode, opts.density), (Mode::Rhythm, 70));
    opts.turn(Part::Tr909, [0, 8, 4, 0]);
    assert_eq!(opts.mode.name(Part::Tr909), "GROOVE");
    opts.turn(Part::Tr909, [-1, 2, 1, 6]);
    assert_eq!(
        (opts.mode, opts.root_name(), opts.scale_name(), opts.density),
        (Mode::Free, "F#", "HARM MIN", 100)
    );
    assert!(seq.back());
    assert_eq!(seq.page, Some(SeqPage::Pattern));
    seq.turn(1, 1);
    assert_eq!((seq.page, seq.transport.bpm), (Some(SeqPage::Tempo), 123));
}

#[test]
fn all_roots_and_scales_keep_tonal_anchors_and_resolve_chromatic_approaches() {
    let edits = Edits::new();
    let at = base(Part::Bass);
    for root in 0..12 {
        for (index, &(_, degrees)) in SCALES.iter().enumerate() {
            for mode in [Mode::Scale, Mode::Approach] {
                let options = Options {
                    root,
                    scale: u8::try_from(index).expect("six scales"),
                    mode,
                    density: 100,
                };
                roll(&edits, at, options, 0x82aa_c3ef);
                let pitches: [_; 64] = core::array::from_fn(|i| {
                    edits
                        .step(address(at, u8::try_from(i).expect("four bars")))
                        .notes()
                        .next()
                        .expect("full density")
                        .number
                });
                assert_eq!(pitches[0], 36 + root);
                let mut outside = 0;
                for (i, &pitch) in pitches.iter().enumerate() {
                    if !degrees.contains(&((pitch - root) % 12)) {
                        assert_eq!(mode, Mode::Approach);
                        assert_eq!(i % 4, 3);
                        let target = pitches[i + 1];
                        assert_eq!(target.abs_diff(pitch), 1);
                        assert!(degrees.contains(&((target - root) % 12)));
                        outside += 1;
                    }
                }
                assert_eq!(outside > 0, mode == Mode::Approach);
            }
        }
    }
}

#[test]
fn free_is_independent_of_key_and_scale_and_reaches_the_full_midi_register() {
    let edits = Edits::new();
    let at = base(Part::Mono);
    let free = Options {
        mode: Mode::Free,
        density: 100,
        ..Options::INITIAL
    };
    let snapshot = || {
        (0..64)
            .map(|i| {
                edits
                    .step(address(at, i))
                    .notes()
                    .next()
                    .expect("full")
                    .number
            })
            .collect::<Vec<_>>()
    };
    roll(&edits, at, free, 0x12345678);
    let first = snapshot();
    assert!(first.iter().any(|&n| n < 12) && first.iter().any(|&n| n > 115));
    assert!((0..12).all(|class| first.iter().any(|n| n % 12 == class)));
    roll(
        &edits,
        at,
        Options {
            root: 11,
            scale: 4,
            ..free
        },
        0x12345678,
    );
    assert_eq!(first, snapshot());
    roll(&edits, at, free, 0x87654321);
    assert_ne!(first, snapshot());
    roll(&edits, at, Options { density: 0, ..free }, 98);
    assert!((0..64).all(|i| edits.step(address(at, i)).notes().next().is_none()));
}

#[test]
fn rhythm_reads_hand_edits_and_the_audition_and_cancel_restores_the_original() {
    let edits = Edits::new();
    let at = base(Part::Polysynth);
    let clip = at.slot.clip(at.part, at.channel);
    let chord = [59, 63, 66, 70].map(|number| Note {
        number,
        velocity: 107,
    });
    for note in chord {
        assert!(edits.write(at, note, false));
    }
    assert!(edits.write(address(at, 5), chord[0], true));
    let hits = || {
        (0..64)
            .map(|i| edits.has_hit(&clip, address(at, i), None))
            .collect::<Vec<_>>()
    };
    let original = hits();
    let same = Options {
        mode: Mode::Rhythm,
        density: 0,
        ..Options::INITIAL
    };
    roll(&edits, at, same, 54);
    assert_eq!(hits(), original);
    let new = Options {
        density: 40,
        ..Options::INITIAL
    };
    roll(&edits, at, new, 721);
    let audition = hits();
    assert_ne!(audition, original);
    roll(&edits, at, same, 62);
    assert_eq!(hits(), audition);
    edits.cancel_preview();
    assert_eq!(hits(), original);
    assert_eq!(edits.step(at).notes().collect::<Vec<_>>(), chord);
}

#[test]
fn partial_roll_and_failed_keep_never_replace_an_existing_pattern() {
    let edits = Edits::new();
    let at = base(Part::Polysynth);
    let clip = at.slot.clip(at.part, at.channel);
    let note = Note {
        number: 70,
        velocity: 104,
    };
    // Leave one bar free; the four-bar destination already owns one.
    for i in 0..15 {
        assert!(edits.write(
            Address {
                house_m7: false,
                channel: Channel::ALL[i / 4],
                bar: u8::try_from(i % 4).expect("bar"),
                part: if i == 0 { at.part } else { Part::Mono },
                ..at
            },
            note,
            false
        ));
    }
    let mut job = Roll::new(Options::INITIAL, 123, at, clip, &edits);
    for _ in 0..63 {
        assert!(!job.advance(&edits));
        assert_eq!(edits.step(at).notes().next(), Some(note));
    }
    assert!(job.advance(&edits));
    assert!(!edits.keep(at, 4));
    edits.cancel_preview();
    assert_eq!(edits.step(at).notes().next(), Some(note));
    assert!((1..64).all(|i| !edits.step(address(at, i)).edited()));
    assert!(
        edits
            .step(Address {
                house_m7: false,
                channel: Channel::Four,
                part: Part::Mono,
                bar: 1,
                ..at
            })
            .edited()
    );
}

#[test]
fn keeping_a_roll_only_writes_the_selected_slot_part_channel_and_bars() {
    for (slot, bars) in [(Slot::KEYS[2].1, 1), (Slot::KEYS[1].1, 2), (Slot::FIRST, 4)] {
        let edits = Edits::new();
        let at = Address {
            house_m7: false,
            channel: Channel::Two,
            slot,
            ..base(Part::Bass)
        };
        let neighbors = [
            Address {
                slot: Slot::KEYS[7].1,
                ..at
            },
            Address {
                house_m7: false,
                channel: Channel::One,
                ..at
            },
            Address {
                house_m7: false,
                part: Part::Polysynth,
                ..at
            },
        ];
        let note = Note {
            number: 41,
            velocity: 103,
        };
        for other in neighbors {
            assert!(edits.write(other, note, false));
        }
        assert_eq!(slot.clip(at.part, at.channel).bars, bars);
        roll(
            &edits,
            at,
            Options {
                density: 100,
                ..Options::INITIAL
            },
            0xc0ffee,
        );
        assert!(
            neighbors
                .iter()
                .all(|&other| edits.step(other).notes().next() == Some(note))
        );
        assert!(edits.keep(at, bars));
        for i in 0..64 {
            assert_eq!(edits.step(address(at, i)).edited(), i < bars * 16);
        }
        assert!(
            neighbors
                .iter()
                .all(|&other| edits.step(other).notes().next() == Some(note))
        );
    }
}

#[test]
fn mutation_preserves_untouched_factory_steps_and_accumulates_across_rolls() {
    let edits = Edits::new();
    let at = base(Part::Bass);
    let options = Options {
        mode: Mode::Mutate,
        ..Options::INITIAL
    };
    roll(&edits, at, options, 123);
    let first: Vec<_> = (0..64).map(|i| edits.preview.get(address(at, i))).collect();
    let changed = first.iter().flatten().count();
    assert!((5..32).contains(&changed));
    roll(&edits, at, options, 826);
    let next: Vec<_> = (0..64).map(|i| edits.preview.get(address(at, i))).collect();
    assert!(
        first
            .iter()
            .zip(&next)
            .all(|(old, new)| old.is_none() || new.is_some())
    );
    assert!(next.iter().flatten().count() > changed);
    assert!(edits.keep(at, 4));
    for i in 0..64 {
        assert_eq!(
            edits.step(address(at, i)).edited(),
            next[usize::from(i)].is_some()
        );
    }
}

#[test]
fn preview_only_reaches_the_selected_slot() {
    let edits = Edits::new();
    for (_, selected) in Slot::KEYS {
        let at = Address {
            slot: selected,
            ..base(Part::Tr909)
        };
        roll(&edits, at, Options::INITIAL, 1);
        for (_, slot) in Slot::KEYS {
            for bar in 0..slot.clip(at.part, at.channel).bars {
                assert_eq!(
                    edits.step(Address { slot, bar, ..at }).edited(),
                    slot == selected,
                    "previewing slot {} while reading slot {} at bar index {bar}",
                    selected.number(),
                    slot.number()
                );
            }
        }
    }
}

#[test]
fn drum_rolls_use_the_kit_map_and_support_independent_voice_edits_after_keep() {
    let edits = Edits::new();
    for part in [Part::Tr808, Part::Tr909] {
        let at = base(part);
        let clip = at.slot.clip(part, at.channel);
        roll(&edits, at, Options::INITIAL, 0x9bad_03ff);
        for i in 0..64 {
            let notes: Vec<_> = edits
                .step(address(at, i))
                .notes()
                .map(|n| n.number)
                .collect();
            assert!(notes.iter().all(|&n| part.drum(n).is_some()));
            if i % 4 == 0 {
                assert!(notes.contains(&36));
            }
            if i % 8 == 4 {
                assert!(notes.contains(&38));
            }
            assert!(!(notes.contains(&42) && notes.contains(&46)));
        }
        roll(
            &edits,
            at,
            Options {
                mode: Mode::Free,
                density: 100,
                ..Options::INITIAL
            },
            1,
        );
        assert!(edits.keep(at, clip.bars));
        assert_eq!(edits.step(at).notes().count(), part.pads().len());
        assert!(edits.write(
            at,
            Note {
                number: 36,
                velocity: 127
            },
            true
        ));
        assert!(!edits.step(at).notes().any(|n| n.number == 36));
        assert_eq!(edits.step(at).notes().count(), part.pads().len() - 1);
        edits.restore(at);
        assert!(!edits.step(at).edited());
    }
}

#[test]
fn tied_303_notes_overlap_on_the_wire_and_keep_the_internal_gate_open() {
    let edits = Box::leak(Box::new(Edits::new()));
    let at = base(Part::Bass);
    let target = (1..=50)
        .find_map(|seed| {
            roll(
                edits,
                at,
                Options {
                    density: 100,
                    ..Options::INITIAL
                },
                seed,
            );
            (1..64).find_map(|i| {
                let old = edits.step(address(at, i - 1));
                let new = edits.step(address(at, i));
                let (a, b) = (old.notes().next()?.number, new.notes().next()?.number);
                (old.tied() && new.slide() == Some(true) && a != b).then_some((
                    usize::from(i) * 320,
                    a,
                    b,
                ))
            })
        })
        .expect("a pair of different notes under one gate");
    assert!(edits.keep(at, 4));
    let mut player = PatternPlayer::new((3200, 1));
    player.edits = edits;
    let mut transport = Transport::INITIAL;
    transport.bpm = 150;
    transport.toggle();
    let mut midi = Vec::new();
    let mut synth = Vec::new();
    let (frame, old, new) = target;
    player
        .render(
            frame + 1,
            transport,
            &Track::rack(Navigation::INITIAL.rack.assignments),
            [true; 4],
            |c, e| {
                if c == at.channel {
                    synth.push((e.frame, e.message));
                }
                Ok(())
            },
            |c, e| {
                if c == at.channel {
                    midi.push((e.frame, e.message));
                }
            },
        )
        .expect("host event sinks");
    let on = midi
        .iter()
        .position(|&(f, m)| f == frame && matches!(m, MidiMessage::On(n) if n.number == new))
        .expect("slid note");
    let off = midi
        .iter()
        .position(|&(f, m)| f == frame && m == MidiMessage::Off(old))
        .expect("release after overlap");
    assert!(on < off);
    assert!(synth.iter().any(|&(f,m)| f == frame && matches!(m, Message::Bass(BassMessage::NoteOn { note, slide: true, .. }) if note == new)));
    assert!(!synth.iter().any(|&(f, m)| f > frame - 320
        && f <= frame
        && m == Message::Bass(BassMessage::NoteOff(old))));
}
