//! Exercise the public processor with the same gestures at several block sizes.
use wavegraph_core::sample::{FromSample, I24};
use wavegraph_core::{Event, Preset, PresetBank, Process, ProcessContext};
use wavegraph_guitar::{Bend, CompactGuitar, Guitar, GuitarVoices, Message, Params, Tone};

fn on(note: u8) -> Message {
    Message::NoteOn {
        note,
        velocity: 100,
    }
}

#[test]
fn a_single_voice_keeps_the_full_pick_and_ignores_stale_note_offs() {
    assert!(GuitarVoices::<0>::new(44_100).is_none());
    let mut lead = GuitarVoices::<1>::new(44_100).expect("audio rate");
    let mut single = Guitar::new(44_100).expect("audio rate");
    lead.apply(on(65));
    lead.render(&mut [0_f32; 509]);
    lead.apply(on(69));
    lead.apply(Message::NoteOff(65));
    single.apply(on(69));
    let mut output = vec![0.; 32_768];
    lead.render(&mut output);
    assert_eq!(output, span(&mut single, 32_768));
}

#[test]
fn encoder_steps_preserve_off_grid_times_and_stop_at_the_native_endpoints() {
    use wavegraph_guitar::parameter::{DELAY, DEPTH, HOLD, RETURN, RISE};
    let mut params = Params::NINE_PM;
    params.turn(DELAY, 1);
    assert_eq!(params.native_value(DELAY), Some(267.));
    for (id, min, max) in [
        (DEPTH, -12., 12.),
        (DELAY, 0., 1000.),
        (RISE, 1., 1000.),
        (HOLD, 0., 1000.),
        (RETURN, 1., 1000.),
    ] {
        for _ in 0..2 {
            params.turn(id, i8::MAX);
        }
        assert_eq!(params.native_value(id), Some(max));
        for _ in 0..2 {
            params.turn(id, i8::MIN);
        }
        assert_eq!(params.native_value(id), Some(min));
    }
}

#[test]
fn bend_plot_tracks_the_pick_and_returns_to_the_center() {
    let bend = Bend {
        depth: 2,
        ..Params::NINE_PM.bend
    };
    let up = bend.curve();
    let down = Bend { depth: -2, ..bend }.curve();
    for (ms, expected) in [(0., 0.), (250., 0.), (400., 2.), (500., 2.), (603., 0.)] {
        let fraction = ms / 603.;
        assert_eq!(up(fraction), expected);
        assert_eq!(down(fraction), -expected);
    }
}

fn span(guitar: &mut Guitar, frames: usize) -> Vec<f32> {
    let mut samples = vec![f32::NAN; frames];
    guitar.render(&mut samples);
    assert!(samples.iter().all(|s| s.is_finite()));
    samples
}

#[test]
fn compact_strings_keep_the_fundamental_and_decay_of_the_full_bank() {
    assert!(size_of::<CompactGuitar>() < 4096);
    for params in [Params::NINE_PM, Params::NYLON, Params::BASS] {
        let mut full = Guitar::new(44_100).expect("audio clock");
        let mut small = CompactGuitar::new(44_100).expect("audio clock");
        for event in [Message::Program(params), on(69)] {
            full.apply(event);
            small.apply(event);
        }
        // After the pick, compare against the same A4 over five successive
        // 100 ms windows. A 440 Hz fundamental makes 44 cycles per window.
        // A small tuning error grows into a phase error as the note rings.
        let mut a = [0_f32; 4410];
        let mut b = [0_f32; 4410];
        for _ in 0..5 {
            full.render(&mut a);
            small.render(&mut b);
            let energy = a.iter().map(|x| x * x).sum::<f32>();
            let error = a
                .iter()
                .zip(b)
                .map(|(&x, y)| (x - y) * (x - y))
                .sum::<f32>();
            assert!(error < 0.05 * energy, "{params:?}: {error} vs {energy}");
        }
    }
}

#[test]
fn compact_chords_keep_headroom_before_integer_conversion() {
    for params in [Params::NINE_PM, Params::NYLON, Params::BASS] {
        let mut guitar = CompactGuitar::new(44_100).expect("audio clock");
        guitar.set_output_gain(0.5);
        guitar.apply(Message::Program(params));
        for chord in [
            [28, 35, 40, 47],
            [53, 57, 60, 64],
            [60, 64, 67, 71],
            [69, 72, 76, 79],
            [72, 73, 74, 75],
        ] {
            for note in chord {
                guitar.apply(Message::NoteOn {
                    note,
                    velocity: 127,
                });
            }
            let mut output = vec![0_f32; 22_050];
            guitar.render(&mut output);
            let peak = output.iter().map(|x| x.abs()).fold(0_f32, f32::max);
            assert!(
                (0.1..1.).contains(&peak),
                "{params:?} {chord:?} peak {peak}"
            );
            guitar.apply(Message::AllNotesOff);
            guitar.render(&mut output);
            assert!(output[2048..].iter().all(|&x| x == 0.));
        }
    }
}

#[test]
fn bass_rearticulates_one_string_while_the_other_rings() {
    let bass = || {
        let mut bank = CompactGuitar::new(44_100).expect("audio clock");
        bank.apply(Message::Program(Params::BASS));
        bank
    };
    let mut pair = bass();
    let mut lower = bass();
    let mut upper = bass();
    // Pick F3, add C4 after 420 ms, then alternate fingers without
    // damping the other string. Compare each interval with two soloists.
    for (note, frames) in [(53, 18_522), (60, 9261), (53, 9702), (60, 22_050)] {
        pair.apply(on(note));
        if note == 53 {
            lower.apply(on(note));
        } else {
            upper.apply(on(note));
        }
        let mut expected = vec![0_f32; frames];
        let mut high = vec![0_f32; frames];
        let mut actual = vec![0_f32; frames];
        lower.render(&mut expected);
        upper.render(&mut high);
        for (sum, sample) in expected.iter_mut().zip(high) {
            *sum += sample;
        }
        pair.render(&mut actual);
        assert_eq!(actual, expected);
    }
    pair.apply(Message::NoteOff(60));
    let mut tail = [0_f32; 4410];
    let mut solo = [0_f32; 4410];
    pair.render(&mut tail);
    lower.render(&mut solo);
    assert_eq!(&tail[2048..], &solo[2048..]);
    assert!(tail[2048..].iter().any(|x| x.abs() > 0.1));
}

#[test]
fn a_harder_d5_scales_the_whole_9pm_note_without_changing_pitch() {
    let play = |velocity| {
        let mut guitar = Guitar::new(48_000).expect("audio rate");
        guitar.apply(Message::NoteOn { note: 74, velocity });
        // Compare 750 ms, including the entire former bend and return.
        span(&mut guitar, 36_000)
    };
    let soft = play(50);
    let loud = play(100);
    assert!(loud.iter().any(|v| v.abs() > 0.01));
    assert!(loud.iter().zip(soft).all(|(a, b)| *a == 2. * b));
}

#[test]
fn sliding_preserves_the_pick_and_moves_note_off_to_the_destination() {
    let mut lead = Guitar::new(48_000).expect("audio rate");
    let mut reference = Guitar::new(48_000).expect("audio rate");
    let slide = |note| Message::Slide { note, velocity: 1 };
    for g in [&mut lead, &mut reference] {
        let mut program = Params::NINE_PM;
        program.bend.depth = 2;
        g.apply(Message::Program(program));
        g.apply(on(69));
        g.apply(Message::PitchBend(-4096));
        span(g, 19_200); // 400 ms into the programmed bend.
        g.apply(Message::Program(Params::NYLON));
    }
    // An instantaneous round trip leaves the original glass string,
    // velocity, phase, bend and wheel exactly as they were.
    lead.apply(slide(74));
    lead.apply(slide(69));
    assert_eq!(span(&mut lead, 128), span(&mut reference, 128));

    // The D has a different body response when picked. Sliding to it
    // must leave the current sample alone and move subsequent samples.
    lead.apply(slide(74));
    lead.apply(Message::NoteOff(69));
    let shifted = span(&mut lead, 4096);
    let held = span(&mut reference, 4096);
    assert_eq!(shifted[0], held[0]);
    assert_ne!(shifted[0], 0.);
    assert_ne!(shifted[1..], held[1..]);
    assert!(shifted[3000..].iter().any(|x| x.abs() > 0.001));
    lead.apply(Message::NoteOff(74));
    assert!(span(&mut lead, 2400)[2016..].iter().all(|&v| v == 0.));

    // A slide without a predecessor opens the gate with the new pick.
    lead.apply(slide(65));
    reference.apply(Message::AllNotesOff);
    span(&mut reference, 2400);
    reference.apply(Message::NoteOn {
        note: 65,
        velocity: 1,
    });
    assert_eq!(span(&mut lead, 1024), span(&mut reference, 1024));
}

fn perform(wheel: Message, block_size: usize) -> Vec<f32> {
    // Program and pick share a frame. Only that pick should hear this
    // program, even when the player selects another one immediately.
    let events = [
        (17, Message::Program(Params::NINE_PM)),
        (17, on(69)),
        (18, Message::Program(Params::NYLON)),
        (2048, wheel),
        (2307, on(74)),
        (2422, Message::NoteOff(69)),
        (3072, Message::PitchBend(0)),
        (5101, Message::AllNotesOff),
    ];
    render_events(
        Guitar::new(48_000).expect("audio clock"),
        block_size,
        &events,
    )
}

fn render_events(
    mut guitar: impl Process<Message>,
    block_size: usize,
    events: &[(usize, Message)],
) -> Vec<f32> {
    let mut out = vec![f32::NAN; 8192];
    for (block, dst) in out.chunks_mut(block_size).enumerate() {
        let start = block.saturating_mul(block_size);
        let end = start.saturating_add(dst.len());
        let incoming: Vec<_> = events
            .iter()
            .filter(|&&(t, _)| (start..end).contains(&t))
            .map(|&(t, message)| Event {
                frame: t.saturating_sub(start),
                port: 0,
                message,
            })
            .collect();
        guitar.process(&mut ProcessContext {
            frames: dst.len(),
            events: &incoming,
            inputs: &[],
            outputs: &mut [dst],
            emit: &mut Err,
        });
    }
    out
}

#[test]
fn slide_at_a_block_boundary_keeps_the_pick_until_the_destination_releases() {
    let play = |block, off| {
        render_events(
            Guitar::new(48_000).expect("rate"),
            block,
            &[
                (0, on(69)),
                (127, Message::PitchBend(-4096)),
                (
                    128,
                    Message::Slide {
                        note: 74,
                        velocity: 1,
                    },
                ),
                (128, Message::NoteOff(off)),
                (257, Message::PitchBend(0)),
                (512, Message::NoteOff(74)),
            ],
        )
    };

    // Releasing the old key after the slide must sound like releasing
    // an unrelated key. The destination owns the 42 ms release.
    let audio = play(128, 69);
    assert_eq!(audio, play(8192, 60));
    assert!(audio[512..2528].iter().any(|&x| x != 0.0));
    assert!(audio[2528..].iter().all(|&x| x == 0.0));
}

#[test]
fn nylon_chords_follow_the_wheel_between_control_updates_at_any_block_size() {
    let play = |block_size, wheel| {
        let mut guitar = CompactGuitar::new(44_118).expect("FM-1 clock");
        guitar.set_output_gain(0.5);
        let events = [
            (0, Message::Program(Params::NYLON)),
            (0, on(60)),
            (128, on(64)),
            (256, on(67)),
            (1027, wheel),
            (1531, on(71)),
            (2048, Message::NoteOff(64)),
            (2753, Message::PitchBend(0)),
            (5101, Message::AllNotesOff),
        ];
        render_events(guitar, block_size, &events)
    };
    let up = play(8192, Message::PitchBend(8191));
    assert_eq!(up, play(128, Message::Control(1, 127)));
    assert_eq!(up, play(113, Message::PitchBend(8191)));

    // The wheel changes the next phase advance during the triad, before
    // the next regular control update. The current sample is unchanged.
    let down = play(1, Message::PitchBend(-8192));
    assert_eq!(&up[..=1027], &down[..=1027]);
    assert_ne!(up[1028], down[1028]);
    assert!(up[7000..].iter().all(|&x| x == 0.));
}

#[test]
fn restriking_a_releasing_nylon_string_cancels_its_old_gate_deadline() {
    let nylon = || {
        let mut guitar = CompactGuitar::new(44_118).expect("FM-1 clock");
        guitar.apply(Message::Program(Params::NYLON));
        guitar
    };
    // A third key must add its own pluck without disturbing either held note.
    let mut chord = nylon();
    let mut sum = [0_f32; 509];
    let mut attack = [0_f32; 509];
    for note in [60, 64, 67] {
        chord.apply(on(note));
        let mut single = nylon();
        single.apply(on(note));
        single.render(&mut attack);
        for (total, sample) in sum.iter_mut().zip(attack) {
            *total += sample;
        }
    }
    chord.render(&mut attack);
    assert_eq!(attack, sum);
    chord.apply(Message::AllNotesOff);
    chord.render(&mut [0_f32; 91]);

    // Repick G during release. Once the other two tails have ended,
    // only the new, still held G should remain, exactly as if played solo.
    let mut solo = nylon();
    let mut expected = [0_f32; 4096];
    let mut actual = [0_f32; 4096];
    solo.apply(on(67));
    solo.render(&mut expected);
    chord.apply(on(67));
    chord.render(&mut actual);
    assert!(expected[2048..].iter().any(|x| x.abs() > 0.01));
    assert_eq!(&actual[2048..], &expected[2048..]);
}

#[test]
fn wheel_changes_the_clock_without_restarting_the_pick() {
    let straight = perform(Message::PitchBend(0), 8192);
    let bent = perform(Message::PitchBend(8191), 8192);
    assert!(bent[..=17].iter().all(|&x| x == 0.));
    // The wheel changes how far the reader will advance AFTER this
    // sample. A fresh pick here would have an attack starting at zero.
    assert_eq!(&bent[..=2048], &straight[..=2048]);
    assert_ne!(bent[2048], 0.);
    assert_ne!(&bent[2049..2307], &straight[2049..2307]);
    assert!(bent[7117..].iter().all(|&x| x == 0.));
    assert_eq!(bent, perform(Message::Control(1, 127), 128));
    assert_eq!(bent, perform(Message::PitchBend(i16::MAX), 113));
    assert_ne!(bent, perform(Message::PitchBend(i16::MIN), 64));
}

#[test]
fn program_is_latched_at_the_pick_and_recall_restores_the_default() {
    let mut a = Guitar::new(44_100).expect("CD rate");
    let mut b = Guitar::new(44_100).expect("CD rate");
    assert_eq!(a.presets().len(), 3);
    assert_eq!(a.presets()[0].name(), "9PM");
    assert_eq!(a.presets()[1].name(), "NYLON");
    assert_eq!(a.presets()[2].name(), "HOOKY");
    assert_eq!(a.presets()[2].params, Params::BASS);
    assert!(a.presets().iter().all(|p| p.params.bend.depth == 0));
    assert_eq!(a.params(), a.presets()[0].params);
    a.apply(on(69));
    b.apply(on(69));
    a.load_preset(a.presets()[1]);
    assert_eq!(a.params().tone, Tone::Nylon);
    assert_eq!(span(&mut a, 22_050), span(&mut b, 22_050));
    a.apply(on(69));
    b.apply(on(69));
    assert_ne!(span(&mut a, 2048), span(&mut b, 2048));
    a.load_preset(a.presets()[0]);
    assert_eq!(a.params(), Params::NINE_PM);
}

#[test]
fn velocity_zero_and_duplicate_off_end_once_then_reset_centers_the_wheel() {
    let mut g = Guitar::new(48_000).expect("valid rate");
    g.apply(on(60));
    g.apply(Message::PitchBend(8191));
    span(&mut g, 400);
    g.apply(Message::NoteOn {
        note: 60,
        velocity: 0,
    });
    assert!(span(&mut g, 128).iter().any(|&v| v != 0.));
    g.apply(Message::NoteOff(60));
    let tail = span(&mut g, 2048);
    assert_ne!(tail[1887], 0.);
    assert!(tail[1888..].iter().all(|&v| v == 0.));
    g.apply(on(67));
    g.apply(Message::Reset);
    assert_eq!(span(&mut g, 128), vec![0.; 128]);
    let mut fresh = Guitar::new(48_000).expect("valid rate");
    fresh.apply(on(67));
    g.apply(on(67));
    assert_eq!(span(&mut g, 8192), span(&mut fresh, 8192));
}

#[test]
fn stealing_and_restriking_do_not_leave_ghost_notes() {
    let mut g = Guitar::new(48_000).expect("valid rate");
    for n in [60, 62, 64, 65, 67, 67] {
        g.apply(on(n));
    }
    // The fifth key stole 60. Its stale release cannot mute 67.
    for n in [60, 62, 64, 65] {
        g.apply(Message::NoteOff(n));
    }
    let mut solo = Guitar::new(48_000).expect("valid rate");
    solo.apply(on(67));
    assert_eq!(span(&mut g, 4096)[2016..], span(&mut solo, 4096)[2016..]);
    g.apply(Message::Control(123, 0));
    assert!(span(&mut g, 4096)[2016..].iter().all(|&s| s == 0.));
}

#[test]
fn extreme_programs_and_sample_rates_are_bounded() {
    assert!(Guitar::new(0).is_none());
    assert!(Guitar::new(192_001).is_none());
    for rate in [8000, 44_100, 48_000, 96_000, 192_000] {
        let mut g = Guitar::new(rate).expect("supported rate");
        g.apply(Message::Program(Params {
            tone: Tone::Glass,
            bend: Bend {
                depth: i8::MAX,
                delay_ms: 0,
                rise_ms: 0,
                hold_ms: u16::MAX,
                return_ms: 0,
            },
        }));
        assert_eq!(
            g.params().bend,
            Bend {
                depth: 12,
                delay_ms: 0,
                rise_ms: 1,
                hold_ms: 1000,
                return_ms: 1
            }
        );
        g.apply(on(255));
        assert_eq!(span(&mut g, 16), vec![0.; 16]);
        for n in [0, 65, 126, 127] {
            g.apply(on(n));
        }
        g.apply(Message::PitchBend(8191));
        span(&mut g, 1024);
        g.apply(Message::Control(120, 0));
        assert_eq!(span(&mut g, 128), vec![0.; 128]);
    }
}

#[test]
fn zero_frame_events_and_pcm_match_float_playback() {
    let mut a = Guitar::new(48_000).expect("rate");
    let mut b = Guitar::new(48_000).expect("rate");
    a.apply(on(69));
    b.process(&mut ProcessContext {
        frames: 0,
        inputs: &[],
        outputs: &mut [&mut [I24::SILENCE; 0]],
        events: &[Event {
            frame: 0,
            port: 0,
            message: on(69),
        }],
        emit: &mut Err,
    });
    let mut pcm = [I24::SILENCE; 4096];
    b.render(&mut pcm);
    assert!(
        span(&mut a, pcm.len())
            .into_iter()
            .map(I24::from_sample)
            .eq(pcm)
    );
}
