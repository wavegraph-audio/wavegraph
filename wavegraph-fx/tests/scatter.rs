//! Previous-cycle slice playback and transport changes through the public Scatter node.

use wavegraph_core::sample::I24;
use wavegraph_core::{Event, Process, ProcessContext};
use wavegraph_fx::{BeatClock, BeatDivision, BeatFx, Message, Scatter};

// At eight frames per second, one quarter-note beat at 60 BPM is eight frames.
const CLOCK: BeatClock = BeatClock {
    beats: BeatDivision::ONE,
    bpm: 60,
};

fn sample(value: i16) -> I24 {
    I24::new_unchecked(i32::from(value) << 8)
}

fn event(frame: usize, message: Message) -> Event<Message> {
    Event {
        frame,
        port: 0,
        message,
    }
}

fn render(scatter: &mut Scatter<'_>, input: &[I24], output: &mut [I24], events: &[Event<Message>]) {
    scatter.process(&mut ProcessContext {
        frames: input.len(),
        inputs: &[input],
        outputs: &mut [output],
        events,
        emit: &mut Err,
    });
}

#[test]
fn repeats_reverses_and_reorders_the_previous_dry_cycle() {
    let mut history = [-1; 16];
    let mut scatter = Scatter::new(&mut history, 8).expect("two eight-frame banks");
    scatter.sync(CLOCK, Some(0));
    scatter.set_enabled(true);

    let mut first = [0, 1, 2, 3, 4, 5, 6, 7].map(sample);
    let mut second = [8, 9, 10, 11, 12, 13, 14, 15].map(sample);
    let mut third = [sample(-1); 8];

    scatter.process_in_place(&mut first);
    assert_eq!(first, [0, 1, 2, 3, 4, 5, 6, 7].map(sample));
    scatter.process_in_place(&mut second);
    assert_eq!(second, [0, 1, 0, 1, 7, 6, 2, 3].map(sample));
    scatter.process_in_place(&mut third);
    assert_eq!(third, [8, 9, 8, 9, 15, 14, 10, 11].map(sample));
}

#[test]
fn bypass_records_and_graph_events_apply_at_their_exact_frames() {
    let mut history = [0; 16];
    let mut scatter = Scatter::new(&mut history, 8).expect("two eight-frame banks");
    let input: [_; 16] = core::array::from_fn(|i| {
        let pcm16 = sample(i16::try_from(i).expect("short block"));
        I24::new_unchecked(pcm16.inner() | 23)
    });
    let mut output = [I24::default(); 16];

    render(
        &mut scatter,
        &[],
        &mut [],
        &[event(0, Message::BeatTime(CLOCK))],
    );
    render(
        &mut scatter,
        &input,
        &mut output,
        &[
            event(10, Message::Enabled(true)),
            event(14, Message::Enabled(false)),
        ],
    );
    assert_eq!(&output[..10], &input[..10]);
    assert_eq!(&output[10..14], &[0, 1, 7, 6].map(sample));
    assert_eq!(&output[14..], &input[14..]);
}

#[test]
fn a_new_downbeat_discards_partial_capture_and_is_independent_of_block_size() {
    let mut whole_history = [0; 16];
    let mut split_history = whole_history;
    let mut whole = Scatter::new(&mut whole_history, 8).expect("two eight-frame banks");
    let mut split = Scatter::new(&mut split_history, 8).expect("two eight-frame banks");
    let input: [_; 32] = core::array::from_fn(|i| sample(i16::try_from(i).expect("short block")));
    let mut output = [I24::default(); 32];
    let mut split_output = output;
    let setup = [
        event(0, Message::BeatTime(CLOCK)),
        event(0, Message::Enabled(true)),
    ];
    for fx in [&mut whole, &mut split] {
        render(fx, &[], &mut [], &setup);
    }

    let downbeat = Message::BeatPhase(0);
    render(&mut whole, &input, &mut output, &[event(13, downbeat)]);
    render(&mut split, &input[..9], &mut split_output[..9], &[]);
    render(
        &mut split,
        &input[9..18],
        &mut split_output[9..18],
        &[
            event(0, Message::BeatTime(CLOCK)),
            event(0, Message::BeatPhase(1 << 29)), // One frame into the second cycle.
            event(4, downbeat),
        ],
    );
    render(
        &mut split,
        &input[18..],
        &mut split_output[18..],
        &[event(0, Message::BeatPhase(5 << 29))], // Five frames after the new downbeat.
    );
    assert_eq!(output, split_output);
    assert_eq!(&output[13..21], &input[13..21]);
    assert_eq!(
        &output[21..29],
        &[13, 14, 13, 14, 20, 19, 15, 16].map(sample)
    );
}

#[test]
fn an_unrepresentable_beat_stays_dry() {
    assert!(Scatter::new(&mut [0; 7], 8).is_none());
    assert!(Scatter::new(&mut [0; 8], 0).is_none());
    let mut history = [37; 16];
    let mut scatter = Scatter::new(&mut history, 8).expect("two eight-frame banks");
    scatter.set_enabled(true);
    for bpm in [0, 30, 240] {
        scatter.sync(BeatClock { bpm, ..CLOCK }, Some(0));
        for value in -16..16 {
            let dry = I24::new_unchecked(value);
            assert_eq!(scatter.tick(dry), dry);
        }
    }
}

#[test]
fn wet_splices_smooth_full_scale_edges_at_the_fm1_frame_rate() {
    let rate = (24_000_000, 544);
    let clock = BeatClock {
        beats: BeatDivision::from_ratio(1, 4).expect("one quarter of a beat"),
        bpm: 120,
    };
    let frames = usize::try_from(clock.beats.frames(clock.bpm, rate).expect("clock"))
        .expect("short beat division");
    let quarter = frames / 4;
    let mut history = vec![0; 2 * frames];
    let mut fx = Scatter::with_rate(&mut history, rate).expect("two capture banks");
    fx.sync(clock, Some(0));
    fx.set_enabled(true);

    let low = sample(i16::MIN);
    let high = sample(i16::MAX);
    for position in 0..frames {
        let dry = if position < quarter { low } else { high };
        assert_eq!(fx.tick(dry), dry);
    }
    let mut output = vec![I24::default(); frames];
    fx.process_in_place(&mut output);

    // The first quarter starts at the negative rail after a positive dry frame.
    // The reverse slice starts at the positive rail after a negative wet frame.
    for (start, from, to) in [(0, high, low), (2 * quarter, low, high)] {
        let edge = &output[start..=start + 16];
        assert!(edge[0].inner().abs_diff(from.inner()) < edge[0].inner().abs_diff(to.inner()));
        assert_eq!(edge[16], to);
        assert!(edge.windows(2).all(|pair| {
            pair[0].inner().abs_diff(to.inner()) >= pair[1].inner().abs_diff(to.inner())
        }));
    }
}

#[test]
fn transport_anchors_keep_previous_audio_when_the_beat_falls_between_frames() {
    // One beat is exactly 5,512.5 frames. Its rounded length drifts half a frame per beat.
    const RATE: u32 = 11_025;
    let clock = BeatClock {
        bpm: 120,
        beats: BeatDivision::ONE,
    };
    let mut history = vec![0; 11_026];
    let mut fx = Scatter::new(&mut history, RATE).expect("two rounded beats of storage");
    fx.set_enabled(true);
    // This low bit survives in dry Q23 but disappears in captured PCM16.
    let dry = I24::new_unchecked(1);
    for frame in 0..(15 * RATE) {
        if frame % 128 == 0 {
            let beat_fraction = (2 * frame) % RATE;
            let phase = (u64::from(beat_fraction) << 32) / u64::from(RATE);
            fx.sync(
                clock,
                Some(u32::try_from(phase).expect("less than one cycle")),
            );
        }
        let out = fx.tick(dry);
        if frame >= RATE {
            assert_eq!(out, I24::default(), "lost captured beat at frame {frame}");
        }
    }
}

#[test]
fn punching_out_moves_smoothly_to_the_full_precision_dry_signal() {
    // At 48 kHz this sixteenth-beat cycle lasts 1,500 frames.
    let clock = BeatClock {
        beats: BeatDivision::from_ratio(1, 16).expect("one sixteenth of a beat"),
        bpm: 120,
    };
    let mut history = [0; 3000];
    let mut fx = Scatter::new(&mut history, 48_000).expect("two 1,500-frame banks");
    fx.sync(clock, Some(0));
    fx.set_enabled(true);
    let captured = sample(i16::MIN);
    let dry = I24::new_unchecked((1 << 23) - 1);
    for _ in 0..1500 {
        assert_eq!(fx.tick(captured), captured);
    }
    for _ in 0..30 {
        assert_eq!(fx.tick(dry), captured);
    }

    fx.set_enabled(false);
    let release: [_; 17] = core::array::from_fn(|_| fx.tick(dry).inner());
    assert!(release[0] < 0, "first dry frame jumps to the other rail");
    assert!(release.windows(2).all(|pair| pair[0] <= pair[1]));
    assert_eq!(
        release[16],
        dry.inner(),
        "bypass must preserve the low eight bits"
    );
}
