//! Compare the ordinary bytecode interpreter with the fixed 909 renderers.

#[path = "../patch.rs"]
mod patch;

use wavegraph_909::{BassDrum, Drive, HandClap, Samples, SnareDrum, Tr909, Voice, Voice::*};
use wavegraph_core::sample::{I24, Sample};
use wavegraph_dsp::{Event, Process, bytecode::Program, dsp::Software};
use wavegraph_voices::pcm::{Message, OneShot};

const SOURCE: &str = include_str!("../tr909.wg");
const CLOCK: (u32, u32) = (24_000_000, 544);

type Child = Box<dyn Process<Message, I24>>;

// This is an independent catalog for the stock patch. The host resolves clip
// names to borrowed PCM and sends each node the events for its own lane.
fn child(node: &wavegraph_compiler::Node) -> (Option<Voice>, Child) {
    let (n, d) = CLOCK;
    let clips = Samples::X0XPROC1;
    match node.kind.as_str() {
        "BassDrum" => (Some(Kick), Box::new(BassDrum::new(n, d).expect("clock"))),
        "SnareDrum" => (Some(Snare), Box::new(SnareDrum::new(n, d).expect("clock"))),
        "HandClap" => (Some(Clap), Box::new(HandClap::new(n, d).expect("clock"))),
        "OneShot" => {
            let (lane, clip) = match node.options[0].1.as_str() {
                "closed_hat" => (ClosedHat, clips.closed_hat),
                "open_hat" => (OpenHat, clips.open_hat),
                "ride" => (Ride, clips.ride),
                _ => unreachable!("factory clip"),
            };
            (
                Some(lane),
                Box::new(OneShot::from_pcm16le(clip).expect("PCM16")),
            )
        }
        "Drive" => (None, Box::new(Drive)),
        _ => unreachable!("909 catalog"),
    }
}

// These hits have distinct hat offsets. Stop the opposite player on each
// hit, including a choke exactly at the start of the second block.
fn commands(lane: Option<Voice>, hits: &[(usize, Voice)]) -> Vec<Event<Message>> {
    hits.iter()
        .filter_map(|&(frame, strike)| {
            let message = match (lane?, strike) {
                (ClosedHat, OpenHat) | (OpenHat, ClosedHat) => Message::Stop,
                (voice, _) if voice == strike => Message::Trigger,
                _ => return None,
            };
            Some(Event {
                frame,
                port: 0,
                message,
            })
        })
        .collect()
}

#[test]
fn seven_processes_match_the_stems_parallel_return_and_clean_key() {
    let graph = patch::compile(SOURCE).expect("Tr909").into_compiled();
    let program = Program::<7>::decode(&graph.bytecode).expect("seven calls");
    let (n, d) = CLOCK;
    let clips = Samples::X0XPROC1;
    let mut kit = Tr909::with_sample_rate(clips, n, d).expect("FM-1 clock");
    let mut rack = kit;

    // Bind native objects by declaration. Find the rendered samples by public
    // outlet name, independently of object order or the specialized bindings.
    let (lanes, mut children): (Vec<_>, Vec<_>) = graph.nodes.iter().map(child).unzip();
    let mut nodes: Vec<_> = children.iter_mut().map(Box::as_mut).collect();
    let mut patch = program.bind_nodes(&mut nodes).expect("standalone ports");
    let bus = |name: &str| {
        let (_, id) = graph
            .outputs
            .iter()
            .find(|(out, _)| out == name)
            .expect("named outlet");
        usize::from(*id)
    };
    let stems = Voice::ALL.map(|v| bus(&format!("{v:?}")));
    let wet = bus("Parallel");

    for hits in [
        &[
            (9, Kick),
            (9, Ride),
            (17, ClosedHat),
            (32, Snare),
            (35, Clap),
            (127, OpenHat),
        ][..],
        &[(0, ClosedHat), (61, Kick), (61, Snare), (99, OpenHat)],
        &[],
    ] {
        let messages: Vec<_> = lanes.iter().map(|&lane| commands(lane, hits)).collect();
        let events: Vec<_> = messages.iter().map(Vec::as_slice).collect();
        let mut buses = [[I24::SILENCE; 128]; 7];
        patch
            .render(&mut Software, &mut buses, &events, |_, e| Err(e))
            .expect("render");

        // A gain of 64 and trims of 192/256 turn one PCM16 count into 256
        // Q23 counts for the kick and 192 for each other drum.
        let mut mix = [I24::SILENCE; 128];
        let mut key = mix;
        let mut start = 0;
        for &(frame, voice) in hits {
            rack.render_driven_mix(&mut mix[start..frame], &mut key[start..frame], [192; 5]);
            rack.trigger(voice);
            start = frame;
        }
        rack.render_driven_mix(&mut mix[start..], &mut key[start..], [192; 5]);
        for frame in 0..128 {
            for &(_, voice) in hits.iter().filter(|&&(offset, _)| offset == frame) {
                kit.trigger(voice);
            }
            let dry = stems.map(|id| buses[id][frame].to_sample::<i16>());
            assert_eq!(kit.next_voices(), dry);
            assert_eq!(key[frame], buses[stems[0]][frame]);
            let [kick, others @ ..] = dry.map(i32::from);
            let parallel = buses[wet][frame].inner();
            assert_eq!(parallel, kick.clamp(-2048, 2048) * 4 * 256);
            let sum = kick * 256 + parallel + others.into_iter().sum::<i32>() * 192;
            assert_eq!(mix[frame], I24::from_pcm_i32(sum));
        }
    }
}

#[test]
fn standalone_drum_models_accept_timed_stops_and_retriggers() {
    let graph = patch::compile(SOURCE).expect("Tr909");
    for node in graph.nodes() {
        let (lane, mut voice) = child(node);
        if !matches!(lane, Some(Kick | Snare | Clap)) {
            continue;
        }
        let mut out = [I24::SILENCE; 192];
        let events = [
            (0, Message::Trigger),
            (64, Message::Stop),
            (128, Message::Trigger),
        ]
        .map(|(frame, message)| Event {
            frame,
            port: 0,
            message,
        });
        voice.process(&mut wavegraph_core::ProcessContext {
            frames: out.len(),
            inputs: &[],
            outputs: &mut [&mut out],
            events: &events,
            emit: &mut Err,
        });
        assert_ne!(out[..64], [I24::SILENCE; 64]);
        assert_eq!(out[64..128], [I24::SILENCE; 64]);
        assert_ne!(out[128..], [I24::SILENCE; 64]);
    }
}

#[test]
fn an_empty_open_clip_has_priority_only_until_the_next_frame() {
    let mut kit = Tr909::new(Samples {
        closed_hat: &[27, 0],
        open_hat: &[],
        ride: &[],
    })
    .expect("whole frames");
    kit.trigger(OpenHat);
    kit.render_driven_mix(&mut [], &mut [], [192; 5]);
    kit.trigger(ClosedHat);
    assert!(!kit.voice_active(ClosedHat));

    // The rack skips the silent block, but time still advances.
    kit.render_driven_mix(&mut [I24::SILENCE], &mut [I24::SILENCE], [192; 5]);
    kit.trigger(ClosedHat);
    assert_eq!(kit.next_voices()[ClosedHat as usize], 27);
}

#[test]
fn cables_and_clip_choices_determine_the_specialization() {
    let bind =
        |source: &str| patch::bind(&patch::compile(source).expect("valid WGL")).expect("valid kit");
    let original = bind(SOURCE);
    let rerouted = SOURCE.replace("kick.out drive.in", "snare.out drive.in");
    assert_ne!(bind(&rerouted), original);
    assert_eq!(
        bind(&rerouted),
        original.replace("drive Kick", "drive Snare")
    );
    let different_clip = SOURCE.replace("clip=open_hat", "clip=ride");
    assert_ne!(bind(&different_clip), original);
    assert_eq!(
        bind(&different_clip),
        original.replace("open_hat: 1", "open_hat: 2")
    );

    // A forward cable changes object IDs without changing the public wiring.
    let forward = SOURCE
        .replace("    node drive   Drive\n", "")
        .replace("patch Tr909", "patch Tr909\n    node drive   Drive");
    assert_eq!(bind(&forward), original);
}

#[test]
fn reject_graphs_the_fixed_kit_cannot_play() {
    for (from, to) in [
        ("clip=ride", "clip=crash"),
        ("clip=ride", "clip=ride start=10"),
        ("cymbals.open", "cymbals.closed"),
        ("node kick    BassDrum", "node kick    SnareDrum"),
        ("node snare   SnareDrum", "node snare   SnareDrum gain=42"),
        ("outlet Parallel  drive.out", "outlet Parallel  kick.out"),
        ("outlet Ride      cymbals.ride", ""),
        (
            "connect kick.out drive.in",
            "gain half kick.out 64\n    connect half.out drive.in",
        ),
    ] {
        let graph = patch::compile(&SOURCE.replace(from, to)).expect("valid WGL");
        assert!(patch::bind(&graph).is_err(), "accepted {to}");
    }
}

#[test]
fn an_intermediate_mix_reports_the_operation_that_would_clip() {
    // Both dry taps are valid, so the first unsupported operation is the
    // saturating mix feeding the parallel path. It has no native node ID.
    let graph = patch::compile(
        "patch Tr909
         node kick BassDrum
         node snare SnareDrum
         mix sum kick.out snare.out
         node drive Drive
         connect sum.out drive.in
         outlet Kick kick.out
         outlet Snare snare.out
         outlet Parallel drive.out
         end",
    )
    .expect("valid WGL");
    let error = patch::bind(&graph).expect_err("intermediate saturation");
    assert!(
        error.contains("line 4:") && error.contains("wide mix"),
        "{error}"
    );
}
