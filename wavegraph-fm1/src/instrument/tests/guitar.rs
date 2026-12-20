use super::*;
use crate::panel::PageButton;

#[test]
fn guitar_opens_with_reverb_only_and_keeps_strip_edits_separate() -> Result<(), Error> {
    for channel in Channel::ALL {
        with_instrument(44_100, |rack| {
            let i = channel.index();
            let mut nav = Navigation::INITIAL;
            nav.focus = channel;
            let original = nav.part();
            let mut tracks = Track::rack(nav.rack.assignments);
            let mut alternate = Sends::GUITAR;
            let mut fx = Fx::INITIAL;
            let mut mixer = Mixer::INITIAL;
            mixer.turn_knobs(channel, [-1, 3, 1, 0]);
            let before = mixer;
            select_instrument(&mut nav, Part::Guitar);
            assert!(tracks[i].sync_strip(channel, &nav, &mut fx, &mut mixer, &mut alternate));
            let program = wavegraph_guitar::PRESETS[usize::from(tracks[i].voice.waveform)];
            assert_eq!(program.params, GuitarParams::NINE_PM);
            assert_eq!(program.params.bend.depth, 0);
            assert_eq!(tracks[i].guitar().0, program.params);
            assert_eq!((mixer.0[i].reverb, mixer.0[i].delay), (80, 0));
            assert_eq!(mixer.0[i].level, before.0[i].level);
            assert_eq!(fx, Fx::INITIAL);

            tracks[i].voice.gate.note = Some(note(69, 110));
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            rack.set_mixer(mixer);
            rack.render(tracks, &mut buses)?;
            let silent = [I24::default(); 128];
            assert_ne!(buses[REVERB_SEND], silent);
            assert_eq!(buses[DELAY_SEND], silent);

            // Turning Echo back up remains effective on later scans.
            mixer.turn_knobs(channel, [0, -2, 10, 0]);
            let edited = mixer;
            assert!(!tracks[i].sync_strip(channel, &nav, &mut fx, &mut mixer, &mut alternate));
            rack.set_mixer(mixer);
            rack.render(tracks, &mut buses)?;
            assert_ne!(buses[DELAY_SEND], silent);

            for (part, expected) in [(original, before), (Part::Guitar, edited)] {
                select_instrument(&mut nav, part);
                assert!(tracks[i].sync_strip(channel, &nav, &mut fx, &mut mixer, &mut alternate));
                assert_eq!(mixer, expected);
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn a_pending_303_recall_updates_the_sends_under_the_guitar_audition() {
    let mut nav = Navigation::INITIAL;
    let mut track = Track::factory(Channel::One, nav.rack.assignments[0]);
    let mut alternate = Sends::GUITAR;
    let mut fx = Fx::INITIAL;
    let mut mixer = Mixer::INITIAL;
    nav.turn_algorithm(2); // Pump Panel uses its own effects and closes both sends.
    select_instrument(&mut nav, Part::Guitar);
    track.sync_strip(Channel::One, &nav, &mut fx, &mut mixer, &mut alternate);
    assert_eq!((mixer.0[0].reverb, mixer.0[0].delay), (80, 0));
    select_instrument(&mut nav, Part::Bass);
    track.sync_strip(Channel::One, &nav, &mut fx, &mut mixer, &mut alternate);
    assert_eq!((mixer.0[0].reverb, mixer.0[0].delay), (0, 0));
}

#[test]
fn bass_and_guitar_slide_both_ways_while_the_first_key_stays_down() -> Result<(), Error> {
    // The same C4 and G4 keys play three different registers. USB notes
    // below must stay at their original pitch in all three cases.
    for (part, program, low, high) in [
        (Part::Bass, 0, 48, 55),
        (Part::Guitar, 0, 60, 67),
        (Part::Guitar, 2, 36, 43),
    ] {
        with_instrument(44_100, |rack| {
            let mut keys = Keyboard::<3>::new();
            select_instrument(&mut keys.nav, part);
            keys.tracks[0] = Track::new(keys.nav.rack.assignments[0]);
            keys.tracks[0].turn_algorithm(View::Scope, None, program);
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            rack.render(keys.tracks, &mut buses)?;
            let mut check = |keys: &Keyboard<3>, expected: &[Event<Message>]| {
                rack.render(keys.tracks, &mut buses)?;
                assert_eq!(rack.events[0].as_slice(), expected, "{part:?}");
                Ok::<_, Error>(())
            };
            let slide = |pitch, velocity| match part {
                Part::Bass => at(BassMessage::NoteOn {
                    note: pitch,
                    accent: velocity >= 100,
                    slide: true,
                }),
                _ => at(Message::Guitar(GuitarMessage::Slide {
                    note: pitch,
                    velocity,
                })),
            };

            keys.press(note(60, 91));
            check(&keys, &[at(part.note_on(note(low, 91), false))])?;
            for _ in 0..4 {
                keys.press(note(67, 110));
                check(&keys, &[slide(high, 110)])?;
                keys.release(67);
                check(&keys, &[slide(low, 91)])?;
            }

            // A USB key can cover two panel keys. Releasing the middle
            // finger silently removes it from the return path.
            keys.press(note(67, 110));
            check(&keys, &[slide(high, 110)])?;
            keys.keys.midi(
                Channel::One,
                MidiAction::On(note(72, 100)),
                &mut keys.tracks[0],
            );
            keys.snapshot();
            check(&keys, &[slide(72, 100)])?;
            keys.release(67);
            check(&keys, &[])?;
            keys.keys
                .midi(Channel::One, MidiAction::Off(72), &mut keys.tracks[0]);
            keys.snapshot();
            check(&keys, &[slide(low, 91)])?;

            // Even a gap shorter than a block must restart the attack.
            keys.release(60);
            keys.press(note(67, 110));
            let attack = at(part.note_on(note(high, 110), false));
            if part == Part::Bass {
                check(&keys, &[attack])?;
            } else {
                check(&keys, &[at(part.note_off(low)), attack])?;
            }
            keys.release(67);
            check(&keys, &[at(part.note_off(high))])?;
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn guitar_replucks_a4_then_follows_the_overlapping_b4_and_back() -> Result<(), Error> {
    with_instrument(44_100, |rack| {
        let mut keys = Keyboard::<2>::new();
        select_instrument(&mut keys.nav, Part::Guitar);
        keys.tracks[0].reassign(Channel::One, keys.nav.rack.assignments[0]);

        // Compare the dry panel output to a single string with no timed
        // bend. Only the first two strikes should excite the string.
        let mut reference = Lead::new(44_100).expect("audio clock");
        assert_eq!(reference.params().bend.depth, 0);
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        let mut dry = [I24::default(); 128];
        let mut play = |keys: &Keyboard<2>, message, blocks| {
            reference.apply(message);
            for _ in 0..blocks {
                rack.render(keys.tracks, &mut buses)?;
                reference.render(&mut dry);
                assert_eq!(buses[Channel::One.source_bus()], dry);
            }
            Ok::<_, Error>(())
        };

        // A short A4, then a harder A4 held past the old 262 ms delay.
        // B4 arrives near the old bend's peak. Lift it while A4 is down.
        let tap = note(69, 60);
        let hold = note(69, 120);
        let upper = note(71, 82);
        keys.press(tap);
        play(&keys, GuitarMessage::note_on(tap, false), 36)?;
        keys.release(69);
        play(&keys, GuitarMessage::NoteOff(69), 20)?;
        keys.press(hold);
        play(&keys, GuitarMessage::note_on(hold, false), 138)?;
        keys.press(upper);
        play(&keys, GuitarMessage::note_on(upper, true), 48)?;
        keys.release(71);
        play(&keys, GuitarMessage::note_on(hold, true), 72)?;
        keys.release(69);
        play(&keys, GuitarMessage::NoteOff(69), 20)
    })
}

#[test]
fn guitar_mode_changes_repick_held_keys_and_keep_the_wheel() -> Result<(), Error> {
    with_instrument(44_100, |rack| {
        let mut keys = Keyboard::<5>::new();
        select_instrument(&mut keys.nav, Part::Guitar);
        keys.tracks[0] = Track::new(keys.nav.rack.assignments[0]);
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        let mut dry = [I24::default(); 128];
        let channel = Channel::One;
        let source = channel.source_bus();
        let wheel = GuitarMessage::Control(1, 64);
        let chord = [note(60, 97), note(64, 83), note(67, 91), note(71, 75)];

        keys.tracks[0].turn_algorithm(View::Scope, None, 1);
        assert_eq!(keys.tracks[0].guitar_mode(), GuitarMode::Poly);
        keys.nav.press(PageButton::Edit);
        assert_eq!(keys.nav.view, View::VoiceMode);
        for n in &chord[..3] {
            keys.press(*n);
        }
        for input in [MidiAction::On(chord[3]), MidiAction::Control(1, 64)] {
            keys.keys.midi(channel, input, &mut keys.tracks[0]);
        }
        keys.snapshot();

        // The fourth note comes from USB. All four have independent pick
        // histories and share the same live pitch wheel.
        let mut reference = wavegraph_guitar::CompactGuitar::new(44_100).expect("audio rate");
        reference.set_output_gain(0.5);
        reference.apply(GuitarMessage::Program(GuitarParams::NYLON));
        reference.apply(wheel);
        for n in chord {
            reference.apply(GuitarMessage::note_on(n, false));
        }
        for _ in 0..40 {
            rack.render(keys.tracks, &mut buses)?;
            reference.render(&mut dry);
            assert_eq!(buses[source], dry);
        }
        keys.release(64);
        reference.apply(GuitarMessage::NoteOff(64));
        for _ in 0..20 {
            rack.render(keys.tracks, &mut buses)?;
            reference.render(&mut dry);
            assert_eq!(buses[source], dry);
        }

        // Changing the allocator must also work if no new key edge arrives.
        keys.tracks[0].edit_voice_mode(1, 0, false, 0);
        assert_eq!(keys.tracks[0].guitar_mode(), GuitarMode::Slide);
        let mut lead = Lead::new(44_100).expect("audio clock");
        lead.apply(GuitarMessage::Program(GuitarParams::NYLON));
        lead.apply(wheel);
        lead.apply(GuitarMessage::note_on(chord[3], false));
        rack.render(keys.tracks, &mut buses)?;
        lead.render(&mut dry);
        assert_eq!(buses[source], dry);

        keys.tracks[0].edit_voice_mode(0, 0, true, 0);
        assert_eq!(keys.tracks[0].guitar_mode(), GuitarMode::Poly);
        rack.render(keys.tracks, &mut buses)?;
        assert_eq!(
            rack.events[0]
                .iter()
                .filter(|e| matches!(e.message, Message::Guitar(GuitarMessage::NoteOn { .. })))
                .count(),
            3
        );
        keys.keys
            .midi(channel, MidiAction::Off(71), &mut keys.tracks[0]);
        keys.release(67);
        keys.release(60);
        for _ in 0..20 {
            rack.render(keys.tracks, &mut buses)?;
        }
        assert_eq!(buses[source], [I24::default(); 128]);
        keys.nav.press(PageButton::Edit);
        assert_eq!(keys.nav.view, View::Scope);
        keys.tracks[0].turn_algorithm(View::Scope, None, 1);
        assert_eq!(keys.tracks[0].guitar_mode(), GuitarMode::Slide);
        Ok(())
    })
}

#[test]
fn bass_guitar_poly_lets_earlier_picks_ring_until_their_own_release() -> Result<(), Error> {
    with_instrument(44_100, |rack| {
        let mut keys = Keyboard::<4>::new();
        select_instrument(&mut keys.nav, Part::Guitar);
        keys.tracks[0] = Track::new(keys.nav.rack.assignments[0]);
        keys.tracks[0].turn_algorithm(View::Scope, None, 2);
        assert_eq!(keys.tracks[0].guitar().0, GuitarParams::BASS);
        assert_eq!(keys.tracks[0].guitar_mode(), GuitarMode::Slide);
        keys.tracks[0].edit_voice_mode(1, 0, false, 0);
        assert_eq!(keys.tracks[0].guitar_mode(), GuitarMode::Poly);

        // Add A1, E2, A2, and C#3 a pick at a time. The reference receives
        // only the new edge, so a retrigger of any held note changes the mix.
        let mut reference = wavegraph_guitar::CompactGuitar::new(44_100).expect("audio clock");
        reference.apply(GuitarMessage::Program(GuitarParams::BASS));
        reference.set_output_gain(0.5);
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        let source = Channel::One.source_bus();
        let mut dry = [I24::default(); 128];
        let mut play = |keys: &Keyboard<4>, message| {
            reference.apply(message);
            for _ in 0..48 {
                rack.render(keys.tracks, &mut buses)?;
                reference.render(&mut dry);
                assert_eq!(buses[source], dry);
            }
            assert_eq!(dry == [I24::default(); 128], keys.piano.held.is_empty());
            Ok::<_, Error>(())
        };
        for (key, pitch) in [(57, 33), (64, 40), (69, 45), (73, 49)] {
            keys.press(note(key, 90));
            play(&keys, GuitarMessage::note_on(note(pitch, 90), false))?;
        }

        // Returning to NYLON restores the panel register. Each release
        // must still damp its original pitch. Leave the low A ringing last.
        keys.tracks[0].turn_algorithm(View::Scope, None, -1);
        assert_eq!(keys.tracks[0].guitar().0, GuitarParams::NYLON);
        for (key, pitch) in [(64, 40), (73, 49), (69, 45), (57, 33)] {
            keys.release(key);
            play(&keys, GuitarMessage::NoteOff(pitch))?;
        }
        Ok(())
    })
}

#[test]
fn guitar_picker_program_and_bend_edits_reach_the_next_pick() -> Result<(), Error> {
    let mut nav = Navigation::SYNTH_RACK;
    select_instrument(&mut nav, Part::Guitar);
    assert_eq!(nav.part(), Part::Guitar);
    let mut track = Track::new(nav.rack.assignments[nav.focus.index()]);
    assert_eq!(track.guitar(), (GuitarParams::NINE_PM, GuitarWheel::Mod(0)));
    let scan = |track: &mut Track, nav: &mut Navigation, algorithm, knobs| {
        nav.turn_algorithm(algorithm);
        track.edit_instrument(nav, 0, algorithm, knobs, false);
    };

    scan(&mut track, &mut nav, 1, [0; 4]);
    assert_eq!(track.guitar().0, GuitarParams::NYLON);
    scan(&mut track, &mut nav, 1, [0; 4]);
    assert_eq!(track.guitar().0, GuitarParams::BASS);
    assert_eq!(track.guitar_mode(), GuitarMode::Slide);

    // Recall and edit in one scan. A dedicated encoder edits the newly
    // selected program and leaves ALGORITHM on the program selector.
    scan(&mut track, &mut nav, 1, [-2, 1, 0, 0]);
    assert_eq!(track.guitar().0.tone, GuitarParams::NINE_PM.tone);
    assert_eq!(track.guitar().0.bend.depth, -2);
    assert_eq!(track.guitar().0.bend.delay_ms, 267);
    scan(&mut track, &mut nav, 0, [0, 0, 1, -1]);
    assert_eq!(track.guitar().0.bend.rise_ms, 115);
    assert_eq!(track.guitar().0.bend.return_ms, 95);
    scan(&mut track, &mut nav, 1, [0; 4]);
    assert_eq!(track.guitar().0, GuitarParams::NYLON);

    nav.press(PageButton::Env);
    scan(&mut track, &mut nav, -3, [1, 2, 3, 4]);
    scan(&mut track, &mut nav, 0, [0, 0, -1, 0]);
    scan(&mut track, &mut nav, 1, [0; 4]);
    let params = track.guitar().0;
    assert_eq!(
        params.bend,
        wavegraph_guitar::Bend {
            depth: -2,
            delay_ms: 267,
            rise_ms: 120,
            hold_ms: 141,
            return_ms: 120,
        }
    );
    track.voice.gate.note = Some(note(69, 103));
    track.poly_keys[0] = PolyKey {
        note: track.voice.gate.note,
        strike: 1,
    };
    let events = track.events(None)?;
    assert_eq!(events[0], at(Message::Assign(track.assignment)));
    assert_eq!(
        events[1],
        at(Message::Guitar(GuitarMessage::Program(params)))
    );
    assert_eq!(
        events.last(),
        Some(&at(Part::Guitar.note_on(note(69, 103), false)))
    );
    nav.press(PageButton::Home);
    scan(&mut track, &mut nav, 2, [0; 4]);
    assert_eq!(track.guitar().0, GuitarParams::NINE_PM);
    Ok(())
}

#[test]
fn four_guitars_keep_separate_strings_and_the_wheel_bends_a_held_note() -> Result<(), Error> {
    with_instrument(44_100, |rack| {
        let mut tracks = Track::rack([Assignment::new(Part::Guitar); CHANNELS]);
        let mut keys = Keys::<1>::new();
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        for (channel, key) in Channel::ALL.into_iter().zip([69, 69, 65, 74]) {
            let track = &mut tracks[channel.index()];
            keys.midi(channel, MidiAction::On(note(key, 100)), track);
            keys.snapshot(channel, track);
        }
        rack.render(tracks, &mut buses)?;
        let [a, b, c, d] = Channel::ALL.map(Channel::source_bus);
        assert_eq!(buses[a], buses[b]);
        assert_ne!(buses[a], buses[c]);
        assert_ne!(buses[c], buses[d]);

        let mut reference = wavegraph_guitar::Guitar::new(44_100).expect("audio clock");
        reference.apply(GuitarMessage::NoteOn {
            note: 69,
            velocity: 100,
        });
        let mut dry = [I24::default(); 128];
        reference.render(&mut dry);
        assert_eq!(buses[a], dry);
        let (channel, cc) = decode_midi([11, 0xb0, 1, 127]).expect("modulation wheel");
        let depth = tracks[0].lfo.depth;
        keys.midi(channel, cc, &mut tracks[0]);
        assert_eq!(tracks[0].lfo.depth, depth);
        reference.apply(GuitarMessage::Control(1, 127));
        for _ in 0..8 {
            reference.render(&mut dry);
            rack.render(tracks, &mut buses)?;
            assert_eq!(buses[a], dry);
            assert_ne!(buses[a], buses[b]);
        }

        use crate::keys::{MidiEvent, decode_input};
        let mut assignments = tracks.map(|track| track.assignment);
        assignments[1] = Assignment::new(Part::Bass);
        for invalid in [
            [14, 0xe1, 0, 0],
            [14, 0xe4, 0, 0],
            [14, 0xe0, 128, 0],
            [11, 0xe0, 0, 0],
        ] {
            assert!(decode_input(invalid, &assignments).is_none());
        }
        for (lo, hi, expected) in [(0, 0, -8192), (0, 64, 0), (31, 64, 31), (127, 127, 8191)] {
            let (channel, action) =
                decode_input([14, 0xe0, lo, hi], &assignments).expect("pitch wheel");
            let packet = MidiEvent {
                channel,
                action,
                epoch: 0,
                generation: assignments[0].generation,
            };
            keys.drain_midi(&mut tracks, core::iter::once(packet), || 0);
            reference.apply(GuitarMessage::PitchBend(expected));
            reference.render(&mut dry);
            rack.render(tracks, &mut buses)?;
            assert_eq!(buses[a], dry);
        }
        keys.drain_midi(&mut tracks, core::iter::empty(), || 1);
        assert_eq!(tracks[0].guitar().1, GuitarWheel::Mod(0));
        tracks[0] = Track::new(Assignment::new(Part::Mono));
        rack.render(tracks, &mut buses)?;
        tracks[0] = Track::new(Assignment::new(Part::Guitar));
        rack.render(tracks, &mut buses)?;
        assert_eq!(buses[a], [I24::default(); 128]);
        assert_ne!(buses[b], [I24::default(); 128]);
        Ok(())
    })
}

#[test]
fn the_first_guitar_pattern_holds_9pm_at_the_played_pitch() -> Result<(), Error> {
    with_instrument(44_100, |rack| {
        let mut tracks = Track::TEST_TRACKS;
        tracks[0] = Track::new(Assignment::new(Part::Guitar));
        assert_eq!(tracks[0].guitar().0, GuitarParams::NINE_PM);
        assert_eq!(tracks[0].guitar().0.bend.depth, 0);
        let clip = Slot::FIRST.clip(Part::Guitar, Channel::One);
        assert_eq!(clip.bars, 4);
        assert_eq!(clip.events[0].message(), MidiMessage::On(note(69, 108)));
        assert_eq!(clip.events[1].message(), MidiMessage::Off(69));
        assert_eq!(clip.events[1].tick(), 48);

        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        rack.sequences = [true, false, false, false];
        rack.transport.toggle();
        let mut reference = wavegraph_guitar::Guitar::new(44_100).expect("audio clock");
        reference.apply(GuitarMessage::NoteOn {
            note: 69,
            velocity: 108,
        });
        // 212 blocks cover 615 ms, past the end of the former timed bend.
        for _ in 0..212 {
            let mut dry = [I24::default(); 128];
            reference.render(&mut dry);
            rack.render(tracks, &mut buses)?;
            assert_eq!(buses[Channel::One.source_bus()], dry);
        }
        Ok(())
    })
}
