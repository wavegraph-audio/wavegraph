use super::*;
use wavegraph_core::component::ComponentTable;

#[test]
fn remapping_an_encoder_does_not_retarget_the_lfo() -> Result<(), Error> {
    with_instrument(44_118, |rack| {
        let assignment = Assignment::new(Part::Supersaw);
        let mut tracks = Track::rack([assignment; CHANNELS]);
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        rack.sequences.fill(false);

        let mut bindings = ComponentTable::<usize, Parameter, 2>::new();
        bindings
            .insert(0, Parameter::Saw(SawParameter::Mix))
            .expect("room for two bindings");
        bindings
            .insert(3, Parameter::Saw(SawParameter::Cutoff))
            .expect("room for two bindings");
        let original = tracks[0];
        tracks[0].turn_bound_knobs(&bindings, View::Scope, [1, 0, 0, 0]);
        assert_eq!(tracks[0].saw.mix, original.saw.mix.saturating_add(1));
        assert_eq!(tracks[0].voice.cutoff_step, original.voice.cutoff_step);
        rack.render(tracks, &mut buses)?;

        // The LFO still targets cutoff, although encoder zero now edits mix.
        tracks[0].lfo.edit(Part::Supersaw, 0, [3, 0, 127, 0], true);
        let mut effective = tracks[0].voice;
        effective.turn_cutoff(18);
        rack.render(tracks, &mut buses)?;
        assert!(rack.events[0].contains(&at(SawMessage::CutoffHz(effective.cutoff_hz()))));
        assert!(rack.events[1].is_empty());
        assert_eq!(rack.previous.as_ref().expect("rendered"), &tracks);
        Ok(())
    })
}

#[test]
fn a_resolved_offset_cannot_edit_another_channel_or_a_replacement() {
    let assignment = Assignment::new(Part::Supersaw);
    let mut tracks = Track::rack([assignment; CHANNELS]);
    let entity = (Channel::One, assignment);
    let route = Routes(&tracks)
        .get(entity)
        .copied()
        .expect("configured route");
    assert!(matches!(route, ModulationRoute::Offset { .. }));
    let offset = ParameterOffset::new(entity, Parameter::Saw(SawParameter::Detune), 16, 1.0)
        .expect("nonzero offset");

    let mut other = tracks[1];
    other.apply_direct(Channel::Two, Some(offset));
    assert_eq!(other, tracks[1]);
    let mut effective = tracks[0];
    effective.apply_direct(Channel::One, Some(offset));
    assert_eq!(
        effective.saw.detune,
        tracks[0].saw.detune.saturating_add(16).min(127)
    );

    let replacement = Assignment {
        generation: 1,
        ..assignment
    };
    tracks[0].reassign(Channel::One, replacement);
    assert!(Routes(&tracks).get(entity).is_none());
    assert!(Routes(&tracks).get((Channel::One, replacement)).is_some());
    let before = tracks[0];
    tracks[0].apply_direct(Channel::One, Some(offset));
    assert_eq!(tracks[0], before);
}

#[test]
fn wavetable_mode_is_applied_before_a_simultaneous_time_edit() {
    use wavegraph_wavetable::Mode;
    let mut track = Track::factory(Channel::One, Assignment::new(Part::Wavetable));
    track.turn_algorithm(View::Scope, None, 2); // Resonant Saw
    let before = track.wave_program();
    assert_eq!(before.scan.mode, Mode::Stepped);
    track.turn_knobs([0, 0, 1, -1]);
    let after = track.wave_program();
    assert_eq!(after.scan.mode, Mode::Envelope);
    assert_eq!(after.scan.travel_ms, before.scan.travel_ms);
    assert_ne!(after.position_envelope, before.position_envelope);
    assert_eq!(after.cursor, 3);
}

#[test]
fn every_parameter_destination_sends_native_changes_and_restores_the_panel() -> Result<(), Error> {
    with_instrument(44_118, |rack| {
        let mut tracks = Track::TEST_TRACKS;
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        rack.sequences.fill(false);
        for part in Part::ALL {
            if part == Part::Bass {
                continue;
            } // Native offsets are also exercised under clip automation.
            let channel = Channel::Two;
            let i = channel.index();
            tracks[i] = Track::factory(channel, Assignment::new(part));
            rack.render(tracks, &mut buses)?;
            for (slot, target) in part.lfo_targets().iter().enumerate() {
                let ModulationRoute::Offset { parameter, span } = target.route else {
                    unreachable!()
                };
                // Check the original encoder mapping independently of the new
                // LFO destination catalog (FM's target order is different).
                let index = if part == Part::Fm {
                    [1, 3, 0, 2][slot]
                } else {
                    slot
                };
                assert_eq!(part.get(index), Some(&parameter));
                let mut heard = false;
                for (wave, sign) in [(2, -1), (3, 1)] {
                    let mut base = tracks[i];
                    base.lfo = crate::lfo::Controls::INITIAL;
                    base.lfo.edit(
                        part,
                        0,
                        [wave, 0, 127, i8::try_from(slot).expect("short catalog")],
                        true,
                    );
                    tracks[i] = base;
                    let mut effective = base;
                    let mut knobs = [0; 4];
                    knobs[index] = sign * i8::try_from(span).expect("parameter range");
                    effective.turn_knobs(knobs);
                    let sent = effective.events(Some(&base))?;
                    heard |= !sent.is_empty();
                    rack.render(tracks, &mut buses)?;
                    assert_eq!(
                        rack.events[i].as_slice(),
                        sent.as_slice(),
                        "{part:?} {}",
                        target.name
                    );
                    assert!(rack.events[0].is_empty());
                    assert_eq!(rack.previous.as_ref().expect("rendered")[i], base);
                    tracks[i].lfo.enabled = false;
                    rack.render(tracks, &mut buses)?;
                    assert_eq!(
                        rack.events[i].as_slice(),
                        base.events(Some(&effective))?.as_slice(),
                        "restore {}",
                        target.name
                    );
                }
                assert!(heard, "{part:?} {} emits a parameter change", target.name);
            }
        }
        Ok(())
    })
}

#[test]
fn retarget_and_mod_wheel_zero_restore_the_latest_manual_value() -> Result<(), Error> {
    with_instrument(44_118, |rack| {
        let mut tracks = Track::TEST_TRACKS;
        let mut buses = [[I24::default(); 128]; BUS_COUNT];
        let mut keys = Keys::<1>::new();
        let part = Part::Supersaw;
        tracks[0] = Track::factory(Channel::One, Assignment::new(part));
        tracks[0].lfo.edit(part, 0, [3, 0, 127, 2], true);
        rack.render(tracks, &mut buses)?;
        tracks[0].turn_knobs([0, 0, 3, 0]);
        tracks[0].lfo.edit(part, 0, [0, 0, 0, 1], false);
        rack.render(tracks, &mut buses)?;
        assert!(rack.events[0].contains(&at(SawMessage::Detune(tracks[0].saw.detune))));
        assert!(rack.events[0].contains(&at(SawMessage::Mix(
            tracks[0].saw.mix.saturating_add(64).min(127)
        ))));
        keys.midi(Channel::One, MidiAction::Control(1, 0), &mut tracks[0]);
        rack.render(tracks, &mut buses)?;
        assert!(rack.events[0].contains(&at(SawMessage::Mix(tracks[0].saw.mix))));
        assert!(tracks[0].lfo.enabled);
        Ok(())
    })
}
