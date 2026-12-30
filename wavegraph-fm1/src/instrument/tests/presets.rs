use super::*;
use crate::panel::PageButton;
use wavegraph_303::Destination;

fn consume_presets(tracks: &mut [Track; CHANNELS], nav: Navigation) {
    for channel in Channel::ALL {
        let i = channel.index();
        tracks[i].sync_panel(nav.bass_presets[i], nav.insert_kinds[i]);
    }
}

#[test]
#[allow(clippy::arithmetic_side_effects)]
fn pump_panel_recall_drives_the_centered_bass() -> Result<(), Error> {
    with_instrument(44_118, |rack| {
        let mut nav = Navigation::INITIAL;
        let mut tracks = Track::rack(nav.rack.assignments);
        nav.turn_algorithm(2);
        consume_presets(&mut tracks, nav);
        assert!(matches!(tracks[0].inserts[0], Insert::Saturator(s) if s.enabled));
        rack.transport.toggle();
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        let mut before = 0.0;
        let mut after = 0.0;
        for _ in 0..180 {
            rack.render(tracks, &mut buses)?;
            for (input, output) in buses[Channel::One.source_bus()]
                .iter()
                .zip(&buses[STRIP_BUS])
            {
                before += f64::from(input.inner()).powi(2);
                after += f64::from(output.inner()).powi(2);
            }
        }
        // Compare the same sequenced phrase immediately before and after the insert.
        assert!(before > 0.0 && after > 4.0 * before);
        Ok(())
    })
}

#[test]
#[allow(clippy::arithmetic_side_effects)]
fn devil_drive_matches_pump_panel_level_with_the_drums_playing() -> Result<(), Error> {
    fn strip_energy(preset: u8) -> Result<[f64; 2], Error> {
        let mut energy = [0.0; 2];
        with_instrument(44_118, |rack| {
            let mut nav = Navigation::INITIAL;
            nav.rack.assignments[2] = Assignment::new(Part::Tr909);
            let mut tracks = Track::rack(nav.rack.assignments);
            let mut mixer = Mixer::INITIAL;
            let mut fx = Fx::INITIAL;
            for channel in [Channel::One, Channel::Two] {
                let i = channel.index();
                nav.focus = channel;
                nav.turn_algorithm(preset.cast_signed() - nav.bass_presets[i].index.cast_signed());
                PRESETS[usize::from(preset)].apply_beat_fx(channel, &mut fx, &mut mixer);
                tracks[i].sync_panel(nav.bass_presets[i], nav.insert_kinds[i]);
            }
            rack.set_mixer(mixer);
            rack.set_fx(fx);
            rack.beat_steps = nav.beat_steps;
            rack.slicer_steps = nav.slicer_steps;
            rack.transport.toggle();
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            // Let the first bar settle, then compare two bars of each factory bass phrase.
            for block in 0..2035 {
                rack.render_with_midi(&tracks, block == 0, &mut buses, |_, _| {})?;
                if block >= 678 {
                    for (sum, strip) in energy.iter_mut().zip(&buses[STRIP_BUS..]) {
                        *sum += strip
                            .iter()
                            .map(|s| f64::from(s.inner()).powi(2))
                            .sum::<f64>();
                    }
                }
            }
            Ok(())
        })?;
        Ok(energy)
    }
    let pump = strip_energy(2)?;
    let devil = strip_energy(6)?;
    for (devil, pump) in devil.into_iter().zip(pump) {
        assert!(pump > 0.0 && devil >= pump);
    }
    Ok(())
}

#[test]
fn latest_snapshot_recalls_each_channel_after_skipped_frames_and_focus_changes() {
    let mut nav = Navigation::INITIAL;
    let mut tracks = Track::rack(nav.rack.assignments);
    let drums = [tracks[2], tracks[3]];

    nav.turn_algorithm(1);
    nav.turn_algorithm(1); // Both snapshots are dropped; CH1 still reaches Pump Panel.
    nav.turn(0, 1);
    nav.turn_algorithm(2); // CH2 starts at Harmony, then reaches ReBirth Bite.
    consume_presets(&mut tracks, nav);

    assert_eq!(nav.focus, Channel::Two);
    for (i, expected) in [(0, 2), (1, 3)] {
        assert_eq!(usize::from(tracks[i].bass_preset.index), expected);
        assert_eq!(tracks[i].bass, PRESETS[expected].controls);
        assert_eq!(tracks[i].voice.waveform, PRESETS[expected].waveform);
        assert_eq!(tracks[i].inserts, PRESETS[expected].inserts);
    }
    assert_eq!([tracks[2], tracks[3]], drums);
}

#[test]
fn repeated_snapshots_preserve_manual_voice_and_insert_edits() {
    let mut nav = Navigation::INITIAL;
    let mut track = Track::factory(Channel::One, nav.rack.assignments[0]);
    nav.turn_algorithm(5);
    track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
    track.bass.turn(Knob::Cutoff, 2);
    track.turn_algorithm(View::Scope, Some(Control::Waveform), -1);
    track.inserts[0].edit([3, -4, 5, 6], true);
    track.inserts[1].edit([1, -20, 8, 0], false);
    let edited = track;

    for _ in 0..3 {
        track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
        assert_eq!(track, edited);
    }

    nav.turn_algorithm(1);
    track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
    assert_eq!(track.bass, PRESETS[6].controls);
    assert_eq!(track.inserts, PRESETS[6].inserts);
}

#[test]
fn later_insert_picker_choice_wins_after_a_skipped_preset_snapshot() {
    let mut nav = Navigation::INITIAL;
    let mut track = Track::factory(Channel::One, nav.rack.assignments[0]);
    nav.turn_algorithm(5); // Acid Pluck selects saturation + phaser; this snapshot is dropped.
    nav.press(PageButton::Fx);
    nav.press(PageButton::Edit);
    nav.turn(2, 0); // Select its second insert.
    nav.turn_algorithm(1); // Advance Phaser -> Flanger.
    assert_eq!(nav.insert_kinds[0][1], InsertKind::Flanger);

    track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
    assert_eq!(track.bass, PRESETS[5].controls);
    assert_eq!(track.inserts[0], PRESETS[5].inserts[0]);
    assert_eq!(track.inserts[1], InsertKind::Flanger.initial(Part::Bass));

    track.inserts[1].edit([5, 0, 0, -8], false);
    let edited = track;
    track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
    assert_eq!(track, edited);
}

#[test]
fn a_whole_bank_turn_recalls_the_same_preset_after_live_edits() {
    let mut nav = Navigation::INITIAL;
    let mut track = Track::factory(Channel::One, nav.rack.assignments[0]);
    track.bass.turn(Knob::Resonance, -30);
    track.turn_algorithm(View::Scope, Some(Control::Muffler), i8::MAX);
    assert_eq!(track.bass.muffler_label(), "2");
    track.inserts[0].edit([0, 0, 0, 40], false);
    let previous_selection = track.bass_preset;

    nav.turn_algorithm(i8::try_from(PRESETS.len()).expect("small sound bank"));
    assert_eq!(nav.bass_presets[0].index, previous_selection.index);
    assert_ne!(nav.bass_presets[0], previous_selection);
    track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
    assert_eq!(track.bass, PRESETS[0].controls);
    assert_eq!(track.inserts, PRESETS[0].inserts);
    assert_eq!(track.bass.muffler_label(), "OFF");

    track.bass.turn(Knob::Accent, -9);
    let edited = track;
    nav.turn_algorithm(0);
    track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
    assert_eq!(track, edited);
}

#[test]
fn instrument_reassignment_retains_the_cursor_and_edited_channel_effects() {
    let mut nav = Navigation::INITIAL;
    nav.turn(0, 1);
    let mut track = Track::factory(Channel::Two, nav.rack.assignments[1]);
    nav.turn_algorithm(4);
    track.sync_panel(nav.bass_presets[1], nav.insert_kinds[1]);
    track.inserts[0].edit([2, -3, 4, 5], false);
    let inserts = track.inserts;
    let cursor = track.bass_preset;

    nav.press(PageButton::Glo);
    nav.turn(1, 0); // Open the focused strip.
    for part in [Part::Mono, Part::Bass] {
        select_instrument(&mut nav, part);
        track.reassign(Channel::Two, nav.rack.assignments[1]);
        assert_eq!(nav.bass_presets[1], cursor);
        track.sync_panel(nav.bass_presets[1], nav.insert_kinds[1]);
        assert_eq!(track.bass_preset, cursor);
        assert_eq!(track.assignment.part, part);
        assert_eq!(track.inserts, inserts);
    }
    assert_eq!(track.bass, PRESETS[5].controls);
    assert_eq!(track.voice.waveform, PRESETS[5].waveform);
}

#[test]
fn skipped_preset_then_reassignment_recovers_numeric_effect_settings() {
    let mut nav = Navigation::INITIAL;
    let mut track = Track::factory(Channel::One, nav.rack.assignments[0]);
    nav.turn_algorithm(5); // Do not consume the phaser preset before changing instruments.
    nav.press(PageButton::Glo);
    nav.turn(1, 0);
    select_instrument(&mut nav, Part::Mono);
    track.reassign(Channel::One, nav.rack.assignments[0]);
    track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);

    assert_eq!(track.assignment.part, Part::Mono);
    assert_eq!(track.bass_preset.index, 5);
    assert_eq!(track.inserts, PRESETS[5].inserts);
    assert_ne!(track.inserts[0], InsertKind::Saturator.initial(Part::Mono));
    assert_ne!(track.inserts[1], InsertKind::Phaser.initial(Part::Mono));
    let mono = track;
    track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
    assert_eq!(track, mono);

    select_instrument(&mut nav, Part::Bass);
    track.reassign(Channel::One, nav.rack.assignments[0]);
    track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
    assert_eq!(track.bass, PRESETS[5].controls);
    assert_eq!(track.voice.waveform, PRESETS[5].waveform);
    assert_eq!(track.inserts, PRESETS[5].inserts);
}

#[test]
fn recall_keeps_held_notes_slide_transpose_and_other_performance_controls() -> Result<(), Error> {
    let mut nav = Navigation::INITIAL;
    let mut track = Track::factory(Channel::One, nav.rack.assignments[0]);
    track.voice.gate = Gate {
        note: Some(note(50, 110)),
        phrase: 7,
    };
    track.voice.transpose = -12;
    track.bass.slide = true;
    track.lfo.enabled = true;
    track.arp.enabled = true;
    track.arp_revision = 19;
    track.voice_tap = false;
    let before = track;

    nav.turn_algorithm(2);
    track.sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
    assert_eq!(track.voice.gate, before.voice.gate);
    assert_eq!(track.voice.transpose, before.voice.transpose);
    assert!(track.bass.slide);
    assert_eq!(track.lfo, before.lfo);
    assert_eq!(track.arp, before.arp);
    assert_eq!(track.arp_revision, before.arp_revision);
    assert_eq!(track.voice_tap, before.voice_tap);
    assert_eq!(track.assignment, before.assignment);
    let events = track.events(Some(&before))?;
    assert!(!events.is_empty());
    assert!(events.iter().all(|event| !matches!(
        event.message,
        Message::Bass(BassMessage::NoteOn { .. } | BassMessage::NoteOff(_))
    )));
    Ok(())
}

#[test]
fn every_preset_uses_post_vca_od_and_home_sel_changes_only_the_scope_source() -> Result<(), Error> {
    let mut nav = Navigation::INITIAL;
    let mut seq = Sequencer::INITIAL;
    let mut sel = crate::panel::SelButton::default();
    for preset in PRESETS {
        let mut track = Track::new(Assignment::new(Part::Bass));
        let before = track;
        track.bass = preset.controls;
        track.voice.waveform = preset.waveform;
        let events = track.events(Some(&before))?;
        assert!(events.contains(&at(BassMessage::Overdrive(
            f32::from(track.bass.detent(Knob::Overdrive)) / 36.0,
        ))));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event.message, Message::Bass(BassMessage::FilterDriveDb(_))))
        );
        assert_eq!(track.bass.readout(Knob::Overdrive).0, b"OVERDRIVE");
        assert_eq!(track.bass.readout(Knob::Overdrive).2, b"PCT  ");
        let saved = track.bass;
        let scope = track.voice_tap;
        let source = sel.scope(&mut nav, &mut seq, true, true, true, 0);
        track.edit_instrument(&nav, 0, 0, [0; 4], source);
        assert_eq!(track.bass, saved);
        assert_eq!(track.voice_tap, !scope);
        assert_eq!(seq.enabled, [true; CHANNELS]);
    }
    Ok(())
}

#[test]
fn a_remote_edit_keeps_clip_resonance_until_mute_restores_the_base() -> Result<(), Error> {
    with_instrument(44_100, |rack| {
        let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        let cc = wavegraph_303::Parameter::Resonance.cc();
        rack.transport.toggle();
        rack.render(tracks, &mut buses)?;
        let (_, owned) = rack
            .bass_automation(Channel::One)
            .expect("playing bass clip");
        let clip_value = owned.get(cc).expect("clip resonance");
        let other = tracks[1].bass;
        tracks[0].set_native(u16::from(cc), 0.87);
        let base = tracks[0].bass.program(tracks[0].voice).resonance;
        assert_ne!(
            wavegraph_303::Parameter::Resonance.message(clip_value),
            BassMessage::Resonance(base)
        );
        rack.render(tracks, &mut buses)?;
        let (_, owned) = rack.bass_automation(Channel::One).expect("still automated");
        assert_eq!(owned.get(cc), Some(clip_value));
        assert!(!rack.events[0].contains(&at(BassMessage::Resonance(base))));
        rack.sequences[0] = false;
        rack.render(tracks, &mut buses)?;
        assert!(rack.events[0].contains(&at(BassMessage::Resonance(base))));
        assert_eq!(tracks[1].bass, other);
        Ok(())
    })
}

#[test]
fn two_handed_303_turns_release_independently_to_the_current_clip() -> Result<(), Error> {
    use wavegraph_303::Parameter::{Cutoff, Overdrive, Resonance};
    use wavegraph_core::parameter::ParameterOwner::{Clip, Manual};

    with_instrument(44_100, |rack| {
        let mut nav = Navigation::INITIAL;
        let mut tracks = Track::rack(nav.rack.assignments);
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        rack.transport.toggle();
        rack.render(tracks, &mut buses)?;
        let initial = rack.player.automation(Channel::One).expect("bass clip");
        let mut latest = initial;
        nav.turn(1, 0);

        // Take both controls, turn cutoff again at its upper stop, then
        // nudge ALGORITHM alone. No incoming CC may reset either timer.
        for block in 0..=544 {
            let (algorithm, knobs) = match block {
                0 => (1, [20, 0, 0, 0]),
                100 => (0, [1, 0, 0, 0]),
                200 => (1, [0; 4]),
                _ => (0, [0; 4]),
            };
            nav.turn_algorithm(algorithm);
            tracks[0].edit_instrument(&nav, 0, algorithm, knobs, false);
            rack.render_with_midi(&tracks, true, &mut buses, |channel, event| {
                if channel == Channel::One
                    && let MidiMessage::Control(cc, value) = event.message
                {
                    latest.set(cc, value);
                }
            })?;

            let controls = rack.player.automation(Channel::One).expect("bass clip");
            assert_eq!(nav.bass_knob(), Some(Knob::Overdrive));
            assert_eq!(controls.owner(Resonance), Clip);
            assert_eq!(
                rack.player
                    .automation(Channel::Two)
                    .expect("other 303")
                    .owner(Cutoff),
                Clip
            );
            // One second is 344 complete blocks plus 68 frames. Expiry
            // must chase the last suppressed CC at its exact sample.
            for (parameter, expiry) in [(Cutoff, 444), (Overdrive, 544)] {
                let cc = parameter.cc();
                let mut edits = rack.events[0].iter().filter(|event| {
                    matches!(event.message, Message::Bass(m) if wavegraph_303::Parameter::from_message(m) == Some(parameter))
                });
                if block < expiry {
                    assert_eq!(controls.owner(parameter), Manual);
                    assert_eq!(controls.get(cc), None);
                    if block == 0 || (parameter == Overdrive && block == 200) {
                        let setting = tracks[0].bass.restore(cc, tracks[0].voice).expect("dial");
                        assert_eq!(edits.next(), Some(&at(setting)));
                    }
                    assert_eq!(edits.next(), None);
                } else if block == expiry {
                    let value = latest.get(cc).expect("latched CC");
                    assert_eq!(controls.owner(parameter), Clip);
                    assert_eq!(controls.get(cc), Some(value));
                    let mut resume = at(parameter.message(value));
                    resume.frame = 68;
                    assert_eq!(edits.next(), Some(&resume));
                }
            }
        }
        assert_ne!(latest.get(Cutoff.cc()), initial.get(Cutoff.cc()));
        nav.press(PageButton::Home);
        nav.turn_algorithm(1);
        consume_presets(&mut tracks, nav);
        assert_eq!(tracks[0].bass, PRESETS[1].controls);
        Ok(())
    })
}

#[test]
fn automated_od_releases_to_the_recalled_preset_when_sequence_is_muted() -> Result<(), Error> {
    with_instrument(44_100, |rack| {
        let mut nav = Navigation::INITIAL;
        let mut tracks = Track::rack(nav.rack.assignments);
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        rack.transport.toggle();
        rack.render(tracks, &mut buses)?;
        let (_, owned) = rack
            .bass_automation(Channel::One)
            .expect("factory automation");
        let amount = f32::from(owned.get(17).expect("CC17")) / 127.0;
        assert!(rack.events[0].contains(&at(BassMessage::Overdrive(amount))));
        assert!(
            !rack.events[0]
                .iter()
                .any(|event| matches!(event.message, Message::Bass(BassMessage::FilterDriveDb(_))))
        );

        nav.turn_algorithm(2);
        tracks[0].sync_panel(nav.bass_presets[0], nav.insert_kinds[0]);
        rack.render(tracks, &mut buses)?;
        assert!(rack.bass_automation(Channel::One).is_some());
        assert!(!rack.events[0].contains(&at(BassMessage::Overdrive(24.0 / 36.0))));
        rack.sequences[0] = false;
        rack.render(tracks, &mut buses)?;
        assert!(rack.bass_automation(Channel::One).is_none());
        assert!(rack.events[0].contains(&at(BassMessage::Overdrive(24.0 / 36.0))));
        assert!(
            !rack.events[0]
                .iter()
                .any(|event| matches!(event.message, Message::Bass(BassMessage::FilterDriveDb(_))))
        );
        Ok(())
    })
}

#[test]
fn midi_and_lfo_od_use_the_overdrive_without_changing_the_saved_amount() -> Result<(), Error> {
    with_instrument(44_100, |rack| {
        let mut tracks = Track::rack(Navigation::INITIAL.rack.assignments);
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        rack.sequences.fill(false);
        let mut keys = Keys::<1>::new();
        let (channel, cc) = decode_midi([11, 0xb0, 17, 93]).expect("CC17");
        keys.midi(channel, cc, &mut tracks[0]);
        tracks[0].lfo.edit(Part::Bass, 0, [3, 0, 95, 7], true);
        let saved = tracks[0].bass;
        rack.render(tracks, &mut buses)?;
        assert!(rack.events[0].iter().any(|event| matches!(event.message,
            Message::Bass(BassMessage::Overdrive(value)) if (value - 93.0 / 127.0).abs() < 0.000_001)));
        assert!(rack.events[0].contains(&at(BassMessage::Modulate(Destination::Overdrive, 1.0))));
        assert_eq!(tracks[0].bass, saved);
        tracks[0].lfo.enabled = false;
        rack.render(tracks, &mut buses)?;
        assert!(rack.events[0].contains(&at(BassMessage::Modulate(Destination::Overdrive, 0.0))));
        assert_eq!(tracks[0].bass, saved);
        Ok(())
    })
}
