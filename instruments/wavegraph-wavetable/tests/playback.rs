//! Verify the independent pitch, frame and envelope clocks through graph events.

use wavegraph_core::sample::{FromSample, I24};
use wavegraph_core::{Event, Process, ProcessContext, Tuning};
use wavegraph_wavetable::{Adsr, BANKS, Bank, Message, Mode, Scan, Wavetable};

fn event(frame: usize, message: Message) -> Event<Message> {
    Event {
        frame,
        port: 0,
        message,
    }
}

fn on(note: u8) -> Message {
    Message::NoteOn {
        note,
        velocity: 127,
    }
}

fn render<S: FromSample<f32>>(voice: &mut Wavetable<'_>, out: &mut [S], events: &[Event<Message>]) {
    voice.process(&mut ProcessContext {
        frames: out.len(),
        inputs: &[],
        outputs: &mut [out],
        events,
        emit: &mut Err,
    });
}

fn command(voice: &mut Wavetable<'_>, message: Message) {
    render::<f32>(voice, &mut [], &[event(0, message)]);
}

#[test]
fn short_sweeps_are_reachable_by_midi_and_relative_encoders() {
    use wavegraph_wavetable::{DESCRIPTORS, Parameter, Preset, parameter::TIME};

    let mut scan = Preset::HOUSE.scan;
    let time = DESCRIPTORS.iter().find(|d| d.id == TIME).expect("TIME");
    assert_eq!((time.from_midi)(0), 50.);
    assert_eq!((time.from_midi)(2), 70.);
    assert_eq!((time.from_midi)(127), 8000.);
    assert_eq!(scan.time_index(), 2);
    assert!(scan.set(TIME, 115.));
    scan.turn(Parameter::Time, 0);
    assert_eq!(scan.travel_ms, 115);
    scan.turn(Parameter::Time, -1);
    assert_eq!(scan.travel_ms, 100);
    scan.turn(Parameter::Time, 1);
    assert_eq!(scan.travel_ms, 150);
    scan.turn(Parameter::Time, i8::MIN);
    assert_eq!(scan.travel_ms, 50);
    for i in 0..=Scan::LAST_TIME {
        assert_eq!(scan.time_index(), i);
        scan.turn(Parameter::Time, 1);
    }
    assert_eq!(scan.travel_ms, 8000);
    for i in (0..=Scan::LAST_TIME).rev() {
        assert_eq!(scan.time_index(), i);
        scan.turn(Parameter::Time, -1);
    }
    assert_eq!(scan.travel_ms, 50);
}

#[test]
fn house_organ_matches_four_explicit_pitches_through_attack_sustain_and_release() {
    use wavegraph_wavetable::{FACTORY_BANKS, PRESETS};

    let tuning = Tuning::new(44_100, 1).expect("sample rate");
    let preset = PRESETS[0];
    let mut chord = Wavetable::new(&tuning, &FACTORY_BANKS).expect("factory banks");
    let mut poly = Wavetable::new(&tuning, &FACTORY_BANKS).expect("factory banks");
    for voice in [&mut chord, &mut poly] {
        command(voice, Message::Scan(preset.scan));
        command(voice, Message::Envelope(preset.envelope));
    }
    command(&mut chord, Message::VoiceMode(preset.mode));

    // Trigger D4. Poly promotes the latest strike to slot zero, so play the
    // expected D2, F2, A2, C3 from the top down for identical summation order.
    let root = 62_u8.saturating_add_signed(preset.transpose);
    command(&mut chord, on(root));
    for note in [48, 45, 41, 38] {
        command(&mut poly, on(note));
    }
    let mut actual = [I24::default(); 128];
    let mut expected = actual;
    for block in 0..160 {
        if block == 80 {
            command(&mut chord, Message::NoteOff(root));
            for note in [38, 41, 45, 48] {
                command(&mut poly, Message::NoteOff(note));
            }
        }
        render(&mut chord, &mut actual, &[]);
        render(&mut poly, &mut expected, &[]);
        assert_eq!(actual, expected);
        if block == 0 {
            assert!(actual.iter().any(|s| s.inner() != 0));
            assert!(chord.frame_position() > 0);
        } else if block == 25 {
            assert_eq!(chord.frame_position(), 0);
        }
    }
    assert!(actual.iter().all(|s| s.inner() == 0));
}

// Constant frames make the crossfade audible as a level, independently of pitch.
fn two_levels() -> [u8; 816 * 2] {
    let mut pcm = [0; 816 * 2];
    pcm[816..].as_chunks_mut::<3>().0.fill([0, 4, 64]); // two Q15 values of 16384
    pcm
}

#[test]
fn bank_changes_reuse_the_original_strike_velocity() {
    let pcm = two_levels();
    let linear = Bank::from_packed12(&pcm).expect("two frames");
    let banks = [linear, linear.with_organ_response()];
    let tuning = Tuning::new(44_100, 1).expect("sample rate");
    let mut voice = Wavetable::new(&tuning, &banks).expect("banks");
    command(&mut voice, Message::Envelope(Adsr::GATE));
    command(
        &mut voice,
        Message::Scan(Scan {
            start: 127,
            ..Scan::RESONANT
        }),
    );

    // A half-scale cycle at one quarter gain gives 1/8 at full velocity.
    // Changing banks twice must restore that level on the same held note.
    let mut out = [0.0_f32; 5];
    render(
        &mut voice,
        &mut out,
        &[
            event(0, on(62)),
            event(1, Message::Bank(1)),
            event(2, Message::Bank(0)),
            event(3, Message::Bank(1)),
            event(
                4,
                Message::NoteOn {
                    note: 62,
                    velocity: 0,
                },
            ),
        ],
    );
    let organ = 0.125 * (64.0 / 127.0);
    assert_eq!(out, [0.125, organ, 0.125, organ, 0.0]);
}

#[test]
fn prepared_banks_validate_geometry_and_cover_both_ends() {
    assert!(Bank::from_packed12(&[]).is_none());
    assert!(Bank::from_packed12(&[0; 815]).is_none());
    assert!(Bank::from_packed12(&vec![0; 816 * 257]).is_none());
    let pcm = two_levels();
    let banks = [Bank::from_packed12(&pcm).expect("two frames")];
    let tuning = Tuning::new(48_000, 1).expect("clock");
    assert!(Wavetable::new(&tuning, &[]).is_none());
    let mut voice = Wavetable::new(&tuning, &banks).expect("catalog");
    command(&mut voice, Message::Envelope(Adsr::GATE));
    command(&mut voice, on(69));
    let position = |start, mode| {
        Message::Scan(Scan {
            start,
            mode,
            ..Scan::RESONANT
        })
    };
    let mut out = [0.0; 5];
    render(
        &mut voice,
        &mut out,
        &[
            event(0, position(0, Mode::Smooth)),
            event(1, position(64, Mode::Smooth)),
            event(2, position(64, Mode::Stepped)),
            event(3, position(255, Mode::Smooth)),
            event(4, Message::NoteOff(69)),
        ],
    );
    assert_eq!(out, [0.0, 0.125 * 129.0 / 256.0, 0.125, 0.125, 0.0]);
}

#[test]
fn position_adsr_scans_both_directions_and_releases_under_the_amp_tail() {
    let pcm = two_levels();
    let banks = [Bank::from_packed12(&pcm).expect("two frames")];
    let tuning = Tuning::new(1_000, 1).expect("clock");
    for (start, end) in [(0, 127), (127, 0), (127, 127)] {
        let mut voice = Wavetable::new(&tuning, &banks).expect("catalog");
        command(
            &mut voice,
            Message::Scan(Scan {
                start,
                end,
                mode: Mode::Envelope,
                ..Scan::RESONANT
            }),
        );
        command(
            &mut voice,
            Message::Envelope(Adsr {
                release_us: 8_000,
                ..Adsr::GATE
            }),
        );
        command(
            &mut voice,
            Message::PositionEnvelope(Adsr {
                attack_us: 4_000,
                decay_us: 2_000,
                sustain_percent: 50,
                release_us: 2_000,
            }),
        );
        let mut out = [0.0; 11];
        render(
            &mut voice,
            &mut out,
            &[event(1, on(60)), event(8, Message::NoteOff(60))],
        );
        assert_eq!(out[0], 0.0);
        let levels = [0.25, 0.5, 0.75, 1.0, 0.625, 0.5, 0.5, 0.125, 0.0, 0.0];
        let gains = [
            1.0,
            1.0,
            1.0,
            1.0,
            1.0,
            1.0,
            1.0,
            49.0 / 64.0,
            36.0 / 64.0,
            25.0 / 64.0,
        ];
        for ((&sample, level), gain) in out[1..].iter().zip(levels).zip(gains) {
            let position =
                f32::from(start) / 127.0 * (1.0 - level) + f32::from(end) / 127.0 * level;
            assert_eq!(sample, 0.125 * position * gain);
        }
    }
}

#[test]
fn held_note_enters_position_mode_and_retimes_without_retriggering() {
    let tuning = Tuning::new(1_000, 1).expect("clock");
    let mut voice = Wavetable::new(&tuning, &BANKS).expect("catalog");
    let mut shape = Adsr {
        attack_us: 8_000,
        ..Adsr::GATE
    };
    command(&mut voice, Message::PositionEnvelope(shape));
    command(&mut voice, on(57));
    render(&mut voice, &mut [0.0; 10], &[]);
    command(
        &mut voice,
        Message::Scan(Scan {
            mode: Mode::Envelope,
            ..Scan::VOCAL
        }),
    );
    assert_eq!(voice.frame(), 0);
    render(&mut voice, &mut [0.0; 4], &[]);
    assert_eq!(voice.frame(), 31);
    shape.attack_us = 16_000;
    command(&mut voice, Message::PositionEnvelope(shape));
    assert_eq!(voice.frame(), 31);
    render(&mut voice, &mut [0.0; 4], &[]);
    assert_eq!(voice.frame(), 47);
    command(&mut voice, on(57));
    assert_eq!(voice.frame(), 0);
}

#[test]
fn scan_duration_follows_elapsed_time_across_pitches_and_sample_rates() {
    for rate in [1_000, 2_000] {
        let tuning = Tuning::new(rate, 1).expect("clock");
        for note in [48, 60] {
            let mut voice = Wavetable::new(&tuning, &BANKS).expect("catalog");
            let scan = Scan {
                mode: Mode::OneShot,
                start: 127,
                end: 0,
                travel_ms: 100,
            };
            command(&mut voice, Message::Scan(scan));
            command(&mut voice, on(note));
            let mut half = vec![0.0; usize::try_from(rate / 20).expect("short interval")];
            assert_eq!(voice.frame(), 63);
            render(&mut voice, &mut half, &[]);
            assert_eq!(voice.frame(), 31);
            command(
                &mut voice,
                Message::Scan(Scan {
                    travel_ms: 200,
                    ..scan
                }),
            );
            assert_eq!(voice.frame(), 31);
            for expected in [15, 0, 0] {
                render(&mut voice, &mut half, &[]);
                assert_eq!(voice.frame(), expected);
            }
            command(
                &mut voice,
                Message::Scan(Scan {
                    mode: Mode::PingPong,
                    ..scan
                }),
            );
            command(&mut voice, on(note));
            for expected in [31, 0, 31, 63, 31] {
                render(&mut voice, &mut half, &[]);
                assert_eq!(voice.frame(), expected);
            }
        }
    }
}

#[test]
fn staggered_notes_keep_independent_scans_across_dma_boundaries() {
    for mode in [Mode::PingPong, Mode::Envelope] {
        check_staggered_notes(mode);
    }
}

fn check_staggered_notes(mode: Mode) {
    let tuning = Tuning::new(24_000_000, 544).expect("clock");
    let mut chord = Wavetable::new(&tuning, &BANKS).expect("catalog");
    let mut early = Wavetable::new(&tuning, &BANKS).expect("catalog");
    let mut late = Wavetable::new(&tuning, &BANKS).expect("catalog");
    for voice in [&mut chord, &mut early, &mut late] {
        command(voice, Message::Bank(1));
        command(
            voice,
            Message::Scan(Scan {
                mode,
                travel_ms: 10,
                ..Scan::VOCAL
            }),
        );
        command(voice, Message::Envelope(Adsr::GATE));
    }
    let mut entire = [0.0; 512];
    render(
        &mut chord,
        &mut entire,
        &[
            event(7, on(57)),
            event(131, on(69)),
            event(355, Message::NoteOff(57)),
        ],
    );
    let mut a = [0.0; 512];
    let mut b = a;
    for (block, (a, b)) in a
        .as_chunks_mut::<128>()
        .0
        .iter_mut()
        .zip(b.as_chunks_mut::<128>().0)
        .enumerate()
    {
        match block {
            0 => render(&mut early, a, &[event(7, on(57))]),
            2 => render(
                &mut early,
                a,
                &[event(
                    99,
                    Message::NoteOn {
                        note: 57,
                        velocity: 0,
                    },
                )],
            ),
            _ => render(&mut early, a, &[]),
        }
        if block == 1 {
            render(&mut late, b, &[event(3, on(69))]);
        } else {
            render(&mut late, b, &[]);
        }
    }
    assert!(b[135..].iter().any(|v: &f32| v.abs() > 0.01));
    for ((out, first), second) in entire.iter().zip(a).zip(b) {
        assert_eq!(*out, first + second);
    }
    assert_eq!(chord.frame(), late.frame());
}

#[test]
fn matching_off_retriggers_and_voice_stealing_on_i24() {
    let tuning = Tuning::new(44_100, 1).expect("clock");
    let mut v = Wavetable::new(&tuning, &BANKS).expect("catalog");
    command(&mut v, Message::Envelope(Adsr::GATE));
    for key in [52, 55, 59, 62, 67] {
        command(&mut v, on(key));
    }
    // This pitch was stolen. A stale off or invalid note must leave the four voices sounding.
    command(&mut v, Message::NoteOff(52));
    command(&mut v, on(200));
    command(&mut v, Message::Bank(99));
    let mut out = [I24::default(); 128];
    render(&mut v, &mut out, &[]);
    let mut expected = Wavetable::new(&tuning, &BANKS).expect("catalog");
    command(&mut expected, Message::Envelope(Adsr::GATE));
    for key in [55, 59, 62, 67] {
        command(&mut expected, on(key));
    }
    let mut four_voices = [I24::default(); 128];
    render(&mut expected, &mut four_voices, &[]);
    assert_eq!(out, four_voices);
    assert!(out.iter().any(|s| s.inner() != 0));
    for key in [55, 59, 62, 67] {
        command(&mut v, Message::NoteOff(key));
    }
    render(&mut v, &mut out, &[]);
    assert!(out.iter().all(|s| s.inner() == 0));
}

#[test]
fn one_root_matches_four_chord_strikes_and_unison_beats() {
    use wavegraph_wavetable::{Chord, VoiceMode};
    let tuning = Tuning::new(44_100, 1).expect("clock");
    let synth = || Wavetable::new(&tuning, &BANKS).expect("factory banks");
    let mut chord = synth();
    command(
        &mut chord,
        Message::VoiceMode(VoiceMode::Chord(Chord::MAJOR.turn(3))),
    );
    command(&mut chord, on(60));
    let mut poly = synth();
    for pitch in [70, 67, 63, 60] {
        command(&mut poly, on(pitch));
    }
    let mut actual = [0.0_f32; 128];
    let mut expected = [0.0_f32; 128];
    render(&mut chord, &mut actual, &[]);
    render(&mut poly, &mut expected, &[]);
    assert_eq!(actual, expected);

    let mut unison = synth();
    let mut single = synth();
    for s in [&mut single, &mut unison] {
        command(s, Message::Envelope(Adsr::GATE));
    }
    command(&mut unison, Message::VoiceMode(VoiceMode::Unison));
    command(&mut unison, on(60));
    command(&mut single, on(60));
    render(&mut unison, &mut actual, &[]);
    render(&mut single, &mut expected, &[]);
    assert!(
        actual
            .iter()
            .zip(expected)
            .any(|(&a, b)| (a - 4.0 * b).abs() > 0.00001)
    );
    command(
        &mut unison,
        Message::NoteOn {
            note: 60,
            velocity: 0,
        },
    );
    render(&mut unison, &mut actual, &[]);
    assert_eq!(actual, [0.0; 128]);
}
