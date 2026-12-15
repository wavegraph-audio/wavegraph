//! Exercise the public processor with the same gestures at several block sizes.
use wavegraph_core::{Event, Preset, PresetBank, Process, ProcessContext};
use wavegraph_guitar::{Bend, Guitar, Message, Params, Tone};
use wavegraph_sample::{FromSample, I24};

fn on(note: u8) -> Message {
    Message::NoteOn {
        note,
        velocity: 100,
    }
}

fn span(guitar: &mut Guitar, frames: usize) -> Vec<f32> {
    let mut samples = vec![f32::NAN; frames];
    guitar.render(&mut samples);
    assert!(samples.iter().all(|s| s.is_finite()));
    samples
}

fn perform(wheel: Message, block_size: usize) -> Vec<f32> {
    let mut guitar = Guitar::new(48_000).expect("valid sample rate");
    let mut out = vec![f32::NAN; 8192];
    // Program and pick share a frame. Only that pick should hear this
    // program, even when the player selects another one immediately.
    let events = [
        (17, Message::Program(Params::STRAIGHT)),
        (17, on(69)),
        (18, Message::Program(Params::NYLON)),
        (2048, wheel),
        (2307, on(74)),
        (2422, Message::NoteOff(69)),
        (3072, Message::PitchBend(0)),
        (5101, Message::AllNotesOff),
    ];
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
    assert_eq!(a.presets()[0].name(), "9PM");
    a.apply(on(69));
    b.apply(on(69));
    a.load_preset(a.presets()[2]);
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
