//! Exercise voice allocation and compare the graph output to independent subtractive voices.

use wavegraph_core::sample::I24;
use wavegraph_core::{Event, Process, ProcessContext};
use wavegraph_polysynth::{
    Adsr, FilterEnvelopeSource, Message, Polysynth, PwmRate, Tuning, Waveform,
};
use wavegraph_voices::SubtractiveVoice;

fn at(frame: usize, message: Message) -> Event<Message> {
    Event {
        frame,
        port: 0,
        message,
    }
}

fn on(note: u8, velocity: u8) -> Message {
    Message::NoteOn { note, velocity }
}

fn render<S>(synth: &mut impl Process<Message, S>, out: &mut [S], events: &[Event<Message>]) {
    synth.process(&mut ProcessContext {
        frames: out.len(),
        inputs: &[],
        outputs: &mut [out],
        events,
        emit: &mut Err,
    });
}

fn pcm<const N: usize>(
    synth: &mut impl Process<Message, I24>,
    events: &[Event<Message>],
) -> [i32; N] {
    let mut out = [I24::MAX; N];
    render(synth, &mut out, events);
    out.map(I24::inner)
}

#[test]
fn suspended_keys_join_the_same_pwm_sweep_as_sounding_keys() {
    let tuning = Tuning::new(44_100, 1).expect("clock");
    let mut bank = Polysynth::<2>::new_with_idle_suspension(&tuning);
    let controls = [
        at(0, Message::Waveform(Waveform::Square)),
        at(0, Message::OscillatorShape(90)),
        at(3, Message::PwmRate(PwmRate::from_tenths_hz(80))),
        at(129, Message::PwmRate(PwmRate::from_tenths_hz(160))),
    ];
    let mut held = SubtractiveVoice::new(&tuning);
    let mut late = held.clone();
    let start = [
        controls[0],
        controls[1],
        controls[2],
        at(11, on(60, 84)),
        controls[3],
    ];
    pcm::<777>(&mut bank, &start);
    pcm::<777>(&mut held, &start);
    pcm::<777>(&mut late, &controls);
    let second = [at(37, on(67, 105))];
    let left = pcm::<512>(&mut held, &[]);
    let right = pcm::<512>(&mut late, &second);
    assert!(right[37..].iter().any(|&s| s != 0));
    assert_eq!(
        pcm::<512>(&mut bank, &second),
        core::array::from_fn(|i| left[i].saturating_add(right[i]))
    );
}

#[test]
fn chord_matches_two_voices_through_live_edits_and_release() {
    let tuning = Tuning::new(48_000, 1).expect("clock");
    let shape = at(3, Message::Waveform(Waveform::Sawtooth));
    let env = at(
        5,
        Message::VcaEnvelope(Adsr {
            release_us: 1_000,
            ..Adsr::GATE
        }),
    );
    let first = at(9, on(60, 95));
    let cutoff = at(42, Message::CutoffHz(750));
    let second = at(57, on(67, 200));
    let lift = at(103, Message::NoteOff(60));
    let edit = at(
        108,
        Message::VcaEnvelope(Adsr {
            release_us: 2_000,
            ..Adsr::GATE
        }),
    );
    let square = at(113, Message::Waveform(Waveform::Square));
    let last = at(149, on(67, 0));

    let filter = at(
        0,
        Message::FilterEnvelope(Adsr {
            attack_us: 1_000,
            release_us: 4_000,
            ..Adsr::GATE
        }),
    );
    let depth = at(51, Message::FilterEnvelopeDepth(75));
    let independent = at(
        106,
        Message::FilterEnvelopeSource(FilterEnvelopeSource::Filter),
    );
    let left = pcm::<257>(
        &mut SubtractiveVoice::new(&tuning),
        &[
            filter,
            shape,
            env,
            first,
            cutoff,
            depth,
            lift,
            independent,
            edit,
            square,
        ],
    );
    let right = pcm::<257>(
        &mut SubtractiveVoice::new(&tuning),
        &[
            filter,
            shape,
            env,
            cutoff,
            depth,
            second,
            independent,
            edit,
            square,
            last,
        ],
    );
    let actual = pcm::<257>(
        &mut Polysynth::<2>::new(&tuning),
        &[
            filter,
            shape,
            env,
            first,
            cutoff,
            depth,
            second,
            lift,
            independent,
            edit,
            square,
            last,
        ],
    );
    assert_eq!(
        actual,
        core::array::from_fn(|i| left[i].saturating_add(right[i]))
    );
    assert!(actual[149..200].iter().any(|&sample| sample != 0));
    assert_eq!(&actual[245..], &[0; 12]);
}

#[test]
fn restrike_refreshes_priority_and_stale_note_offs_leave_the_new_owner_playing() {
    let tuning = Tuning::new(48_000, 1).expect("clock");
    let mut synth = Polysynth::<2>::new(&tuning);
    let samples = pcm::<7>(
        &mut synth,
        &[
            at(0, Message::Waveform(Waveform::Square)),
            at(0, on(40, 8)),
            at(0, on(41, 16)),
            at(1, on(40, 24)),
            at(2, on(42, 32)),
            at(2, Message::NoteOff(41)),
            at(3, on(40, 0)),
            at(3, on(43, 8)),
            at(4, Message::NoteOff(40)),
            at(5, Message::NoteOff(42)),
            at(6, on(43, 0)),
        ],
    );
    // All oscillators are within the positive half of their first square cycle.
    assert_eq!(
        samples,
        [98_301, 163_835, 229_369, 163_835, 163_835, 32_767, 0]
    );
}

#[test]
fn the_oldest_release_is_reused_before_a_fresher_tail() {
    let tuning = Tuning::new(48_000, 1).expect("clock");
    let shape = at(0, Message::Waveform(Waveform::Square));
    let env = at(
        0,
        Message::VcaEnvelope(Adsr {
            release_us: 4_000,
            ..Adsr::GATE
        }),
    );
    let a = at(0, on(48, 96));
    let b = at(1, on(55, 32));
    let off_b = at(9, Message::NoteOff(55));
    let off_a = at(12, Message::NoteOff(48));
    let c = at(16, on(60, 65));
    let left = pcm::<97>(&mut SubtractiveVoice::new(&tuning), &[shape, env, a, off_a]);
    let right = pcm::<97>(
        &mut SubtractiveVoice::new(&tuning),
        &[shape, env, b, off_b, c],
    );
    let actual = pcm::<97>(
        &mut Polysynth::<2>::new(&tuning),
        &[shape, env, a, b, off_b, off_a, c],
    );
    assert_eq!(
        actual,
        core::array::from_fn(|i| left[i].saturating_add(right[i]))
    );
}

#[test]
fn one_voice_accepts_zero_frame_messages_and_ignores_unplayable_strikes() {
    let tuning = Tuning::new(8_000, 1).expect("clock");
    let mut synth = Polysynth::<1>::new(&tuning);
    let mut reference = SubtractiveVoice::new(&tuning);
    let setup = [
        at(0, Message::Waveform(Waveform::Triangle)),
        at(0, on(64, 103)),
    ];
    render::<f32>(&mut synth, &mut [], &setup);
    let mut actual = [1.0_f32; 129];
    let mut expected = [0.0; 129];
    render(&mut reference, &mut expected, &setup);
    render(
        &mut synth,
        &mut actual[..51],
        &[at(20, on(255, 127)), at(37, on(127, 127))],
    );
    render(&mut synth, &mut actual[51..], &[]);
    assert_eq!(actual, expected);
}

#[test]
fn zero_voices_overwrites_the_output_with_silence() {
    let tuning = Tuning::new(48_000, 1).expect("clock");
    let mut synth = Polysynth::<0>::new(&tuning);
    assert_eq!(
        pcm::<65>(
            &mut synth,
            &[at(0, on(60, 127)), at(42, Message::NoteOff(60))]
        ),
        [0; 65]
    );
}

#[test]
fn restriking_and_stealing_a_held_voice_restart_its_attack() {
    let tuning = Tuning::new(1_000, 1).expect("one frame per millisecond");
    let mut synth = Polysynth::<1>::new(&tuning);
    let samples = pcm::<8>(
        &mut synth,
        &[
            at(0, Message::Waveform(Waveform::Square)),
            at(
                0,
                Message::VcaEnvelope(Adsr {
                    attack_us: 4_000,
                    ..Adsr::GATE
                }),
            ),
            at(0, on(24, 8)),
            at(2, on(24, 8)),
            at(4, on(28, 8)),
            at(5, Message::NoteOff(24)),
        ],
    );
    assert_eq!(
        samples,
        [8191, 16383, 8191, 16383, 8191, 16383, 24575, 32767]
    );
}

#[test]
fn a_repeated_pitch_attacks_from_its_own_release_tail() {
    let tuning = Tuning::new(48_000, 1).expect("clock");
    let events = [
        at(0, Message::Waveform(Waveform::Triangle)),
        at(
            0,
            Message::VcaEnvelope(Adsr {
                attack_us: 500,
                release_us: 2_000,
                ..Adsr::GATE
            }),
        ),
        at(0, on(60, 100)),
        at(37, Message::NoteOff(60)),
        at(54, on(60, 120)),
    ];
    assert_eq!(
        pcm::<130>(&mut Polysynth::<4>::new(&tuning), &events),
        pcm::<130>(&mut SubtractiveVoice::new(&tuning), &events)
    );
}

#[test]
fn a_large_chord_clips_only_after_all_voices_have_been_summed() {
    let tuning = Tuning::new(48_000, 1).expect("clock");
    for shape in [Waveform::Square, Waveform::Sawtooth] {
        let shape = at(0, Message::Waveform(shape));
        let mut events = vec![shape];
        let mut sum = [0_i32; 513];
        for note in 36..68 {
            let key = at(0, on(note, 127));
            events.push(key);
            let voice = pcm::<513>(&mut SubtractiveVoice::new(&tuning), &[shape, key]);
            for (dst, sample) in sum.iter_mut().zip(voice) {
                *dst = dst.saturating_add(sample);
            }
        }
        let clipped = sum.map(|s| s.clamp(I24::MIN.inner(), I24::MAX.inner()));
        assert_ne!(sum[0], clipped[0]);
        assert_eq!(
            pcm::<513>(&mut Polysynth::<32>::new(&tuning), &events),
            clipped
        );
    }
}
