//! Compare sample-accurate patch rendering with playing the instrument directly.
use wavegraph_303::{Message, Muffler, Tb303, VoiceParams, Waveform};
use wavegraph_core::sample::{I24, Sample};
use wavegraph_dsp::{Event, Port, Process, ProcessContext, bytecode::Program, dsp::Software};

const RATE: f32 = 24_000_000.0 / 544.0;
const PROGRAM: &[u8] = &[1, 1, 0, 0, 1]; // Call object 0 with one signal output.

fn at(frame: usize, message: Message) -> Event<Message> {
    Event {
        frame,
        port: 0,
        message,
    }
}

fn note(note: u8, accent: bool, slide: bool) -> Message {
    Message::NoteOn {
        note,
        accent,
        slide,
    }
}

#[test]
#[cfg(feature = "catalog")]
fn catalog_accents_and_both_slide_sources_match_native_notes() {
    use wavegraph_303::{INSTRUMENT, tb03::SLIDE_CC};
    use wavegraph_core::midi::{MidiMessage::*, Note};
    use wavegraph_instrument::Message::{Midi, Reset, Slide};

    let mut catalog = INSTRUMENT.instantiate(48_000, &[]).expect("303");
    let mut native = Tb303::new(48_000.0)
        .with_compact_ladder()
        .with_output_gain(0.125)
        .with_idle_suspension();

    let key = |number, velocity| Note { number, velocity };
    let slide = |v| Midi(Control(SLIDE_CC, v));
    let event = |frame, message| Event {
        frame,
        port: 0,
        message,
    };
    let inputs = [
        event(0, Midi(On(key(36, 99)))),
        event(128, Midi(On(key(43, 100)))),
        // Only this note sees CC102 high. Releasing its predecessor
        // at the same frame must leave the new gate open.
        event(257, slide(64)),
        event(257, Midi(On(key(48, 99)))),
        event(257, Midi(Off(43))),
        event(257, slide(63)),
        event(384, Midi(On(key(41, 99)))),
        event(512, Slide(key(36, 100))),
        // Two ordinary notes after reset expose a stale slide latch.
        event(640, slide(127)),
        event(640, Reset),
        event(640, Midi(On(key(38, 99)))),
        event(768, Midi(On(key(45, 100)))),
        event(896, Midi(Off(45))),
    ];
    let notes = [
        at(0, note(36, false, false)),
        at(128, note(43, true, false)),
        at(257, note(48, false, true)),
        at(384, note(41, false, false)),
        at(512, note(36, true, true)),
        at(640, Message::Reset),
        at(640, note(38, false, false)),
        at(768, note(45, true, false)),
        at(896, Message::NoteOff(45)),
    ];

    let mut actual = [I24::SILENCE; 1024];
    let mut expected = actual;
    catalog.process(&mut ProcessContext {
        frames: actual.len(),
        inputs: &[],
        outputs: &mut [&mut actual],
        events: &inputs,
        emit: &mut Err,
    });
    native.process(&mut ProcessContext {
        frames: expected.len(),
        inputs: &[],
        outputs: &mut [&mut expected],
        events: &notes,
        emit: &mut Err,
    });
    assert!(actual.iter().any(|&s| s != I24::SILENCE));
    assert_eq!(actual, expected);
}

#[test]
fn oscillator_wraps_are_relative_to_the_block_across_timed_events() {
    // A4 advances by exactly 1/64 turn per sample at this rate.
    let mut bass = Tb303::new(28_160.0).with_idle_suspension();
    let mut render = |frames, events: &[Event<Message>]| {
        let mut output = [0.0_f32; 160];
        bass.process(&mut ProcessContext {
            frames,
            inputs: &[],
            outputs: &mut [&mut output[..frames]],
            events,
            emit: &mut Err,
        });
        bass.last_cycle_start()
    };
    assert_eq!(render(128, &[]), None);
    let events = [
        at(11, note(69, true, false)),
        at(81, Message::Resonance(1.0)),
        at(145, Message::CutoffHz(500.0)),
    ];
    assert_eq!(render(160, &events), Some(138));
    assert_eq!(render(40, &[]), None);
    assert_eq!(render(4, &[]), Some(2));
}

#[test]
fn patch_matches_direct_rendering_across_notes_panel_changes_and_release() {
    let mut bass = Tb303::new(RATE);
    let program = Program::<1>::decode(PROGRAM).expect("303 patch");
    let mut objects: [&mut dyn Process<Message, f32>; 1] = [&mut bass];
    assert_eq!(objects[0].inlets(), [Port::Message]);
    assert_eq!(objects[0].outlets(), [Port::Signal]);
    let mut patch = program.bind(&mut objects).expect("mono source");
    let mut bus = [[f32::NAN; 97]];
    let events = [
        at(5, note(36, true, false)),
        at(29, Message::CutoffHz(850.0)),
        at(29, Message::Waveform(Waveform::Square)),
        at(29, Message::AttackSeconds(0.012)),
        at(29, Message::FilterDriveDb(18.0)),
        at(53, note(43, false, true)),
        at(54, Message::NoteOff(36)),
        at(70, Message::NoteOff(43)),
    ];
    patch
        .render(&mut Software, &mut bus, &[&events], |_, e| Err(e))
        .expect("phrase");

    let mut voice = Tb303::new(RATE);
    let mut expected = [0.0; 97];
    voice.render(&mut expected[..5]);
    voice.apply(note(36, true, false));
    voice.render(&mut expected[5..29]);
    voice.params.cutoff_hz = 850.0;
    voice.params.waveform = Waveform::Square;
    voice.params.attack_s = 0.012;
    voice.params.filter_drive_db = 18.0;
    voice.render(&mut expected[29..53]);
    voice.apply(note(43, false, true));
    voice.render(&mut expected[53..70]);
    voice.apply(Message::NoteOff(43));
    voice.render(&mut expected[70..]);
    assert_eq!(bus[0], expected);
    assert!(expected[70..].iter().any(|&s| s != 0.0));

    patch
        .render(&mut Software, &mut bus, &[], |_, e| Err(e))
        .expect("release tail");
    expected.fill(0.0);
    voice.render(&mut expected);
    assert_eq!(bus[0], expected);
}

#[test]
fn controls_while_stopped_apply_in_order_without_advancing_the_voice() {
    let mut bass = Tb303::new(RATE);
    let program = Program::<1>::decode(PROGRAM).expect("303 patch");
    let mut objects: [&mut dyn Process<Message, f32>; 1] = [&mut bass];
    let mut patch = program.bind(&mut objects).expect("mono source");
    let events = [
        note(36, false, false),
        Message::Resonance(0.75),
        Message::EnvOctaves(2.5),
        Message::DecaySeconds(0.3),
        Message::Accent(0.9),
        Message::TuningSemitones(-0.5),
        Message::Reset,
        note(48, true, true), // Closed gate after reset triggers a fresh attack.
        note(128, false, false),
        Message::CutoffHz(f32::NAN),
        Message::Resonance(2.0),
        Message::AttackSeconds(-0.01),
        Message::AttackSeconds(f32::NAN),
        Message::FilterDriveDb(-1.0),
        Message::FilterDriveDb(37.0),
    ]
    .map(|message| at(0, message));
    patch
        .render(&mut Software, &mut [[]], &[&events], |_, e| Err(e))
        .expect("zero frames");
    let mut bus = [[f32::NAN; 129]];
    patch
        .render(&mut Software, &mut bus, &[], |_, e| Err(e))
        .expect("first audio");

    let mut voice = Tb303::new(RATE);
    voice.params = VoiceParams {
        resonance: 0.75,
        env_oct: 2.5,
        decay_s: 0.3,
        accent: 0.9,
        tuning_st: -0.5,
        ..Default::default()
    };
    let mut expected = [0.0; 129];
    voice.apply(note(48, true, false));
    voice.render(&mut expected);
    assert_eq!(bus[0], expected);
}

#[test]
fn pcm_output_saturates_at_both_rails() {
    let mut bass = Tb303::new(RATE);
    // Exaggerate the resonance makeup to exercise both rails in one note.
    bass.params.bass_makeup = 50.0;
    let params = bass.params;
    let program = Program::<1>::decode(PROGRAM).expect("303 patch");
    let mut objects: [&mut dyn Process<Message, I24>; 1] = [&mut bass];
    let mut patch = program.bind(&mut objects).expect("PCM source");
    let mut bus = [[I24::MAX; 1024]];
    patch
        .render(
            &mut Software,
            &mut bus,
            &[&[at(3, note(43, true, false))]],
            |_, e| Err(e),
        )
        .expect("PCM audio");

    let mut voice = Tb303::new(RATE);
    voice.params = params;
    let mut expected = [0.0; 1024];
    voice.render(&mut expected[..3]);
    voice.apply(note(43, true, false));
    voice.render(&mut expected[3..]);
    assert!(expected.iter().any(|&x| x > 1.0));
    assert!(expected.iter().any(|&x| x < -1.0));
    #[allow(
        clippy::cast_possible_truncation,
        reason = "PCM quantization truncates toward zero."
    )]
    for (&pcm, x) in bus[0].iter().zip(expected) {
        let quantized = (x * 8_388_608.0) as i32;
        assert_eq!(
            pcm.inner(),
            quantized.clamp(I24::MIN.inner(), I24::MAX.inner())
        );
    }
}

#[test]
fn output_gain_preserves_hot_voice_shape_before_pcm_saturation() {
    const GAIN: f32 = 0.0625;
    const FRAMES: usize = 8192;
    let mut unity = Tb303::new(RATE);
    let mut quieter_float = Tb303::new(RATE).with_output_gain(GAIN);
    let mut quieter_pcm = Tb303::new(RATE).with_output_gain(GAIN);
    let params = VoiceParams {
        cutoff_hz: 1200.0,
        resonance: 0.94,
        filter_drive_db: 28.0,
        accent: 0.9,
        ..VoiceParams::default()
    };
    unity.params = params;
    quieter_float.params = params;
    quieter_pcm.params = params;
    let events = [
        at(0, note(38, true, false)),
        at(4096, note(45, false, true)),
    ];
    let program = Program::<1>::decode(PROGRAM).expect("303 patch");
    let mut raw = [[0.0_f32; FRAMES]];
    let mut scaled = [[0.0_f32; FRAMES]];
    let mut pcm = [[I24::default(); FRAMES]];
    for (voice, output) in [(&mut unity, &mut raw), (&mut quieter_float, &mut scaled)] {
        let mut objects: [&mut dyn Process<Message, f32>; 1] = [voice];
        program
            .bind(&mut objects)
            .expect("float source")
            .render(&mut Software, output, &[&events], |_, event| Err(event))
            .expect("hot float phrase");
    }
    let mut objects: [&mut dyn Process<Message, I24>; 1] = [&mut quieter_pcm];
    program
        .bind(&mut objects)
        .expect("PCM source")
        .render(&mut Software, &mut pcm, &[&events], |_, event| Err(event))
        .expect("hot PCM phrase");

    assert!(raw[0].iter().any(|sample| sample.abs() > 1.0));
    let peak = raw[0]
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    assert!(
        scaled[0].iter().all(|sample| sample.abs() < 1.0),
        "raw peak {peak}"
    );
    for ((&raw, &scaled), &pcm) in raw[0].iter().zip(&scaled[0]).zip(&pcm[0]) {
        assert_eq!(scaled, raw * GAIN);
        assert_eq!(pcm, scaled.to_sample::<I24>());
    }
    // If gain were applied after clamping, every sample would remain at or below
    // GAIN. These overrange raw samples retain their shape in the attenuated PCM.
    assert!(
        pcm[0]
            .iter()
            .any(|sample| sample.to_sample::<f32>().abs() > GAIN)
    );
}

#[test]
fn output_gain_rejects_invalid_values() {
    for gain in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.01, 1.01] {
        assert!(std::panic::catch_unwind(|| Tb303::new(RATE).with_output_gain(gain)).is_err());
    }
}

#[test]
fn modulation_follows_automation_and_retargeting_restores_the_base() {
    use wavegraph_303::Destination::{Pitch, Resonance};
    fn render(events: &[Event<Message>]) -> [f32; 512] {
        let mut out = [0.0; 512];
        Tb303::new(RATE).process(&mut ProcessContext {
            frames: out.len(),
            inputs: &[],
            outputs: &mut [&mut out],
            events,
            emit: &mut Err,
        });
        out
    }
    let actual = render(&[
        at(0, Message::Modulate(Pitch, 0.5)),
        at(0, note(48, true, false)),
        at(64, Message::TuningSemitones(3.0)),
        at(128, Message::Modulate(Resonance, 0.25)),
        at(256, Message::Resonance(0.625)),
        at(384, Message::Modulate(Resonance, 0.0)),
    ]);
    let expected = render(&[
        at(0, Message::TuningSemitones(1.0)),
        at(0, note(48, true, false)),
        at(64, Message::TuningSemitones(4.0)),
        at(128, Message::TuningSemitones(3.0)),
        at(128, Message::Resonance(0.75)),
        at(256, Message::Resonance(0.875)),
        at(384, Message::Resonance(0.625)),
    ]);
    assert!(actual.iter().any(|&s| s != 0.0));
    assert_eq!(actual, expected);
}

#[test]
fn clean_tap_matches_a_bypassed_voice_and_preserves_the_driven_outlet() {
    let new = || {
        Tb303::new(RATE)
            .with_output_gain(0.0625)
            .with_idle_suspension()
    };
    let (mut split, mut overdrive, mut dry) = (new(), new(), new());
    let drive = at(5, Message::Overdrive(2.0 / 3.0));
    for block in 0..240 {
        let changes = match block {
            0 => vec![at(11, note(41, true, false))],
            7 => vec![at(3, Message::Muffler(Muffler::Two))],
            31 => vec![at(7, note(53, false, true)), at(95, Message::NoteOff(53))],
            219 => vec![at(99, Message::Muffler(Muffler::One))],
            220 => vec![at(17, note(44, true, false))],
            230 => vec![at(63, Message::Muffler(Muffler::Off))],
            _ => vec![],
        };
        let mut driven_events = changes.clone();
        if block == 0 {
            driven_events.insert(0, drive);
        }
        let mut expected = [[I24::default(); 128]; 2];
        for (out, (instrument, events)) in expected
            .iter_mut()
            .zip([(&mut overdrive, &driven_events), (&mut dry, &changes)])
        {
            instrument.process(&mut ProcessContext {
                frames: out.len(),
                inputs: &[],
                outputs: &mut [&mut out[..]],
                events,
                emit: &mut Err,
            });
        }
        let [mut driven, mut clean] = [[I24::default(); 128]; 2];
        split.process_with_clean_tap(&mut driven, &mut clean, &driven_events);
        assert_eq!([driven, clean], expected);
        assert_eq!(split.last_cycle_start(), overdrive.last_cycle_start());
    }
}
