//! Dry outlets, independently patchable voices and sample-timed kit behavior.

#[path = "../patch.rs"]
mod patch;

use wavegraph_808::{
    BassDrum, Controls, Cowbell as CowbellVoice, HandClap, HiHat, Message, Metal, SnareDrum, Tr808,
    Voice, Voice::*,
};
use wavegraph_core::sample::{FromSample, I24, Sample};
use wavegraph_dsp::{Event, Process, bytecode::Program, dsp::Software};

const RATE: (u32, u32) = (24_000_000, 544);

fn kit() -> Tr808 {
    Tr808::new(RATE.0, RATE.1).expect("FM-1 clock")
}

fn event<M>(frame: usize, message: M) -> Event<M> {
    Event {
        frame,
        port: 0,
        message,
    }
}

fn render<const N: usize>(kit: &mut Tr808, events: &[Event<Message>]) -> [[i16; N]; 7] {
    let program = Program::<1>::decode(&[1, 1, 0, 0, 7]).expect("kit call");
    let mut nodes: [&mut dyn Process<Message, I24>; 1] = [kit];
    let mut buses = [[I24::from_sample(17_i16); N]; 7];
    program
        .bind(&mut nodes)
        .expect("one mix and six stems")
        .render(&mut Software, &mut buses, &[events], |_, e| Err(e))
        .expect("timed hits");
    buses.map(|b| b.map(Sample::to_sample))
}

#[test]
fn kit_and_standalone_voices_keep_the_same_clock_limits() {
    for (num, den, valid) in [
        (1, 0, false),
        (999, 1, false),
        (1000, 1, true),
        (768_000, 2, true),
        (384_001, 1, false),
    ] {
        assert_eq!(Tr808::new(num, den).is_some(), valid);
        assert_eq!(HandClap::new(num, den).is_some(), valid);
    }
}

#[test]
fn midi_wiring_round_trips_and_matches_direct_strikes() {
    let routes = [
        (36, Kick),
        (38, Snare),
        (42, ClosedHat),
        (46, OpenHat),
        (39, Clap),
        (56, Cowbell),
    ];

    for (key, voice) in routes {
        assert_eq!(voice.midi_note(), key);
        assert_eq!(Message::note_on(key, 0), None);
        let hit = Message::note_on(key, 83).expect("mapped key");
        assert_eq!(
            render::<128>(&mut kit(), &[event(19, hit)]),
            render::<128>(&mut kit(), &[event(19, Message::Strike(voice, 83))])
        );
    }

    for key in 0..=u8::MAX {
        let expected = routes
            .iter()
            .find_map(|&(note, voice)| (key == note).then_some(voice));
        assert_eq!(Voice::from_midi_note(key), expected, "MIDI key {key}");
    }
}

#[test]
fn midi_retriggers_chords_and_mix_taps_survive_block_boundaries() {
    let mut whole = kit();
    let mut split = whole;
    let strike =
        |frame, note, velocity| event(frame, Message::note_on(note, velocity).expect("mapped"));
    let hits = [
        strike(19, 36, 84),
        strike(19, 38, 72),
        strike(19, 42, 60),
        strike(19, 39, 72),
        strike(19, 56, 93),
        strike(65, 38, 111),
        strike(127, 36, 83),
        strike(128, 46, 113),
    ];
    let all = render::<256>(&mut whole, &hits);
    let a = render::<128>(&mut split, &hits[..hits.len() - 1]);
    let b = render::<128>(&mut split, &[strike(0, 46, 113)]);
    for ((bus, a), b) in all.iter().zip(a).zip(b) {
        assert_eq!(bus[..128], a);
        assert_eq!(bus[128..], b);
        assert!(bus[..19].iter().all(|&s| s == 0));
    }
    for i in 0..256 {
        let sum: i32 = all[1..].iter().map(|bus| i32::from(bus[i])).sum();
        assert_eq!(
            i32::from(all[0][i]),
            sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX))
        );
    }
    for voice in Voice::ALL {
        assert!(all[voice.outlet()].iter().any(|&s| s != 0));
    }
    assert_eq!(Message::note_on(36, 0), None);
    assert_eq!(Message::note_on(51, 127), None);
}

const SOURCE: &str = include_str!("../tr808.wg");

#[test]
fn a_patch_of_standalone_children_matches_the_kit_stems() {
    // Execute the unmodified WGL bytecode through Process, independently
    // of the generated direct calls used in both of the kit's renderers.
    let graph = patch::compile(SOURCE)
        .expect("808 signal patch")
        .into_compiled();
    let program = Program::<7>::decode(&graph.bytecode).expect("seven native calls");
    let mut children: Vec<Box<dyn Process<u8, I24>>> = graph
        .nodes
        .iter()
        .map(|node| -> Box<dyn Process<u8, I24>> {
            let (n, d) = RATE;
            match node.kind.as_str() {
                "BassDrum" => Box::new(BassDrum::new(n, d).expect("clock")),
                "SnareDrum" => Box::new(SnareDrum::new(n, d).expect("clock")),
                "HandClap" => Box::new(HandClap::new(n, d).expect("clock")),
                "Metal" => Box::new(Metal::new(n, d).expect("clock").with_cowbell_outlet()),
                "ClosedHat" => Box::new(HiHat::closed(n, d).expect("clock")),
                "OpenHat" => Box::new(HiHat::open(n, d).expect("clock")),
                "Cowbell" => Box::new(CowbellVoice::new(n, d).expect("clock")),
                _ => unreachable!("808 catalog"),
            }
        })
        .collect();
    let mut nodes: Vec<_> = children.iter_mut().map(Box::as_mut).collect();
    let mut patch = program.bind_nodes(&mut nodes).expect("voice ports");
    let stems = Voice::ALL.map(|voice| {
        let name = format!("{voice:?}");
        let (_, bus) = graph
            .outputs
            .iter()
            .find(|(out, _)| *out == name)
            .expect("stem");
        usize::from(*bus)
    });
    let mut kits = [kit(); 6];
    for block in 0..4 {
        let hits: &[Event<u8>] = if block == 2 {
            &[event(23, 71), event(108, 90)]
        } else {
            &[]
        };
        let messages: Vec<_> = graph
            .nodes
            .iter()
            .map(|node| if node.kind == "Metal" { &[][..] } else { hits })
            .collect();
        let mut buses = [[I24::default(); 128]; 8];
        patch
            .render(&mut Software, &mut buses, &messages, |_, e| Err(e))
            .expect("render");
        for ((voice, kit), bus) in Voice::ALL.into_iter().zip(&mut kits).zip(stems) {
            let strikes: Vec<_> = hits
                .iter()
                .map(|h| event(h.frame, Message::Strike(voice, h.message)))
                .collect();
            let outputs = render::<128>(kit, &strikes);
            assert_eq!(
                outputs[voice.outlet()],
                buses[bus].map(Sample::to_sample::<i16>)
            );
            assert_eq!(outputs[0], outputs[voice.outlet()]);
        }
    }
}

#[test]
fn signal_cables_determine_the_specialized_taps() {
    let bind = |source: &str| patch::bind(&patch::compile(source).expect("valid signal graph"));
    let original = bind(SOURCE).expect("factory wiring");

    // Declaring Metal after its three consumers changes the object IDs.
    // Both taps must still come from the same earlier call in the schedule.
    let forward = SOURCE.replace("    node bank Metal\n", "").replace(
        "node bell Cowbell",
        "node bell Cowbell\n    node bank Metal",
    );
    assert_eq!(bind(&forward).expect("forward references"), original);

    let rewired = SOURCE.replace("bank.hats open.in", "bank.pair open.in");
    let variant = bind(&rewired).expect("open hat listening to the pair");
    assert_eq!(
        variant,
        original.replace("HiHat(true) <- hats", "HiHat(true) <- pair")
    );
    assert_ne!(original, variant);

    // This is valid as a general signal graph, but the fixed kit cannot
    // use a PCM drum output as the free-running bank.
    let invalid = SOURCE.replace("bank.hats open.in", "closed.out open.in");
    assert!(
        bind(&invalid)
            .expect_err("wrong source")
            .contains("Metal outlet")
    );

    // An extra outlet must not expose a raw oscillator as a triggerable drum.
    let exposed = SOURCE
        .replace("outlet bell", "outlet raw bank.pair\n    outlet bell")
        .replace(
            "outlet Kick      kick.out",
            "outlet Kick kick.out\n    outlet Raw metal.raw",
        );
    assert!(bind(&exposed).expect_err("raw tap").contains("raw Metal"));
}

#[test]
fn overlapping_hats_and_cowbell_share_phase_and_ring_independently() {
    let mut hats = kit();
    let mut bell = kit();
    let mut both = kit();
    for (frame, voice) in [(0, Cowbell), (7, OpenHat), (31, ClosedHat), (99, Cowbell)] {
        let solo = if voice == Cowbell {
            &mut bell
        } else {
            &mut hats
        };
        solo.trigger(voice, 103);
        both.trigger(voice, 103);
        for _ in 0..frame + 128 {
            let a = hats.next_voices();
            let b = bell.next_voices();
            let c = both.next_voices();
            for i in 0..6 {
                assert_eq!(i32::from(c[i]), i32::from(a[i]) + i32::from(b[i]));
            }
        }
    }
    assert!(both.voice_active(Cowbell));
    both.send(Message::Stop);
    assert_eq!(both.next_voices(), [0; 6]);
}

#[test]
fn mix_and_sidechain_match_the_stems_across_retriggers_and_silent_spans() {
    let mut stems = kit();
    let mut rack = kit();
    for (frames, hits) in [
        (0, &[OpenHat][..]),
        (3, &[ClosedHat, Clap, Cowbell][..]),
        (1, &[Kick, Snare][..]),
        (33, &[Cowbell, Clap][..]),
        (79, &[OpenHat, Kick][..]),
        (30_000, &[][..]),
        (17, &[Cowbell, ClosedHat][..]),
    ] {
        for &voice in hits {
            stems.trigger(voice, 119);
            rack.trigger(voice, 119);
        }
        let mut mix = vec![1_i16; frames];
        let mut key = mix.clone();
        rack.render_mix_kick(&mut mix, &mut key);
        for (mix, key) in mix.into_iter().zip(key) {
            let voices = stems.next_voices();
            let sum: i32 = voices.into_iter().map(i32::from).sum();
            assert_eq!(
                i32::from(mix),
                sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX))
            );
            assert_eq!(key, voices[0]);
        }
    }
}

#[test]
fn cowbell_has_both_tuned_partials_and_clap_has_four_noise_bursts() {
    for rate in [32_000, 48_000] {
        let mut kit = Tr808::new(rate, 1).expect("clock");
        kit.trigger(Cowbell, 110);
        kit.trigger(Clap, 110);
        let frames: Vec<_> = (0..rate / 4).map(|_| kit.next_voices()).collect();
        let frames_per_ms = usize::try_from(rate / 1_000).expect("32 or 48 frames per ms");
        let ms = |time: usize| time * frames_per_ms;
        // A Hann window keeps the abrupt strike out of the frequency estimate.
        let window = &frames[ms(10)..ms(70)];
        let window_len = f64::from(u32::try_from(window.len()).expect("60 ms of samples"));
        let power = |hz: f64| {
            let mut real = 0.;
            let mut imag = 0.;
            for (i, frame) in (0_u32..).zip(window) {
                let t = f64::from(i) * core::f64::consts::TAU;
                let hann = 0.5 - 0.5 * (t / window_len).cos();
                let (sin, cos) = (t * hz / f64::from(rate)).sin_cos();
                let sample = hann * f64::from(frame[Cowbell as usize]);
                real += sample * cos;
                imag += sample * sin;
            }
            real * real + imag * imag
        };
        let between = power(660.0);
        assert!(power(540.5) > 100.0 * between && power(800.0) > 100.0 * between);

        let clap_energy = |start| {
            frames[ms(start)..ms(start + 3)]
                .iter()
                .map(|f| i64::from(f[Clap as usize]).pow(2))
                .sum::<i64>()
        };
        for onset in [0, 10, 20, 30] {
            assert!(clap_energy(onset) > 2 * clap_energy(onset + 6));
        }
        assert!(clap_energy(60) > 4 * clap_energy(180));
    }
}

#[test]
fn simultaneous_hats_make_a_short_open_hat_in_either_order() {
    let mut reference = kit();
    let expected = render::<2048>(
        &mut reference,
        &[
            event(0, Message::Strike(OpenHat, 108)),
            event(0, Message::Strike(ClosedHat, 77)),
        ],
    );
    assert!(expected[ClosedHat.outlet()].iter().all(|&v| v == 0));
    assert!(expected[OpenHat.outlet()][..200].iter().any(|&v| v != 0));
    assert!(!reference.voice_active(OpenHat));
    for (first, second) in [
        ((ClosedHat, 77), (OpenHat, 108)),
        ((OpenHat, 108), (ClosedHat, 77)),
    ] {
        let mut kit = kit();
        render::<0>(&mut kit, &[event(0, Message::Strike(first.0, first.1))]);
        assert_eq!(
            render::<2048>(&mut kit, &[event(0, Message::Strike(second.0, second.1))]),
            expected
        );
    }
    let mut ringing = kit();
    render::<2048>(&mut ringing, &[event(0, Message::Strike(OpenHat, 108))]);
    assert!(ringing.voice_active(OpenHat));
    render::<2048>(&mut ringing, &[event(0, Message::Strike(ClosedHat, 77))]);
    assert!(!ringing.voice_active(OpenHat));
}

#[test]
fn velocity_accent_and_voice_levels_are_independent() {
    let hits = |kick| {
        [
            event(0, Message::Strike(Kick, kick)),
            event(0, Message::Strike(Snare, 82)),
        ]
    };
    let base = render::<512>(&mut kit(), &hits(64));
    let loud = render::<512>(&mut kit(), &hits(112));
    assert_ne!(base[Kick.outlet()], loud[Kick.outlet()]);
    assert_eq!(base[Snare.outlet()], loud[Snare.outlet()]);
    let peak = |s: &[i16]| s.iter().map(|s| s.unsigned_abs()).max().expect("nonempty");
    let mut accented = kit();
    accented.send(Message::Accent(127));
    let accented = render::<512>(&mut accented, &hits(64));
    for v in [Kick, Snare] {
        assert!(peak(&accented[v.outlet()]) > peak(&base[v.outlet()]));
    }
    let mut muted = kit();
    muted.send(Message::Level(Kick, 0));
    let muted = render::<512>(&mut muted, &hits(64));
    assert_eq!(muted[0], base[Snare.outlet()]);
}

#[test]
fn kick_settles_near_51_hz_and_decay_changes_the_tail_at_two_rates() {
    for rate in [32_000_u32, 48_000] {
        let mut kick = BassDrum::new(rate, 1).expect("clock");
        let mut short = kick;
        short.set_decay(0);
        kick.set_decay(127);
        short.trigger(100);
        kick.trigger(100);
        let mut tail = [0_i64; 2];
        let mut crossings = Vec::new();
        let mut previous = 0;
        for frame in 0..rate / 2 {
            let long = kick.next_frame();
            let short = short.next_frame();
            if frame > rate / 8 && previous < 0 && long >= 0 {
                crossings.push(frame);
            }
            if frame > rate / 4 {
                tail[0] += i64::from(short).pow(2);
                tail[1] += i64::from(long).pow(2);
            }
            previous = long;
        }
        assert!(crossings.len() >= 15);
        for pair in crossings.windows(2) {
            assert!((rate / 52..=rate / 50).contains(&(pair[1] - pair[0])));
        }
        assert!(tail[1] > tail[0] * 20);

        // At velocity 100 the max-decay body still peaks near 377 PCM16
        // counts one second after the strike.
        for _ in rate / 2..rate {
            kick.next_frame();
        }
        let peak = (0..rate / 20)
            .map(|_| kick.next_frame().unsigned_abs())
            .max()
            .expect("nonempty tail window");
        assert!((360..=395).contains(&peak), "{rate} Hz, tail peak {peak}");
    }
    assert!(Tr808::new(0, 1).is_none() && Tr808::new(44_100, 0).is_none());
}

#[test]
fn snare_tone_changes_the_shell_pitch_and_snappy_adds_wires() {
    let snare = |tone, snappy| {
        let mut kit = kit();
        kit.send(Message::Controls(Controls {
            snare_tone: tone,
            snappy,
            ..Controls::INITIAL
        }));
        render::<4096>(&mut kit, &[event(0, Message::Strike(Snare, 110))])[Snare.outlet()]
    };
    let crossings = |s: &[i16]| s.windows(2).filter(|p| p[0] < 0 && p[1] >= 0).count();
    let low = crossings(&snare(0, 0));
    let high = crossings(&snare(127, 0));
    assert!((15..=17).contains(&low));
    assert!((29..=31).contains(&high));
    assert!(crossings(&snare(127, 127)) > high * 3);
}
