//! Playback contracts observable from a patch.

use wavegraph_core::sample::FromSample;
use wavegraph_core::{Event, Process, ProcessContext};
use wavegraph_sampler::{Message, Sampler};

fn event(frame: usize, message: Message) -> Event<Message> {
    Event {
        frame,
        port: 0,
        message,
    }
}

fn process<S: FromSample<i16>>(voice: &mut Sampler<'_>, out: &mut [S], events: &[Event<Message>]) {
    voice.process(&mut ProcessContext {
        frames: out.len(),
        inputs: &[],
        outputs: &mut [out],
        events,
        emit: &mut Err,
    });
}

#[test]
fn native_frames_survive_block_boundaries_and_eof_stays_silent() {
    let mut voice =
        Sampler::from_pcm16le(&[0x00, 0x80, 0x34, 0x12, 0xff, 0x7f]).expect("whole PCM frames");
    let mut out = [99_i16; 3];
    process(&mut voice, &mut out, &[event(2, Message::Trigger)]);
    assert_eq!(out, [0, 0, i16::MIN]);
    process(&mut voice, &mut out, &[]);
    assert_eq!(out, [0x1234, i16::MAX, 0]);
    process(&mut voice, &mut out, &[]);
    assert_eq!(out, [0; 3]);
}

#[test]
fn retrigger_stop_and_ties_take_effect_before_the_addressed_frame() {
    use Message::{Stop, Trigger};

    let mut voice = Sampler::from_pcm16le(&[1, 0, 2, 0, 3, 0]).expect("whole PCM frames");
    let mut out = [99_i16; 8];
    let events = [
        event(0, Trigger),
        event(2, Trigger),
        event(3, Trigger),
        event(3, Stop),
        event(5, Stop),
        event(5, Trigger),
    ];
    process(&mut voice, &mut out, &events);
    assert_eq!(out, [1, 2, 1, 0, 0, 1, 2, 3]);
}

#[test]
fn zero_frame_calls_deliver_events_without_consuming_pcm() {
    let mut voice = Sampler::from_pcm16le(&[0, 0x80, 0, 0x40]).expect("whole PCM frames");
    process::<f32>(&mut voice, &mut [], &[event(0, Message::Trigger)]);
    process::<f32>(&mut voice, &mut [], &[]);
    let mut out = [9.0_f32; 3];
    process(&mut voice, &mut out, &[]);
    assert_eq!(out, [-1.0, 0.5, 0.0]);
}

#[test]
fn empty_clips_are_silent_and_partial_frames_are_rejected() {
    assert!(Sampler::from_pcm16le(&[1, 0, 2]).is_none());
    let mut voice = Sampler::from_pcm16le(&[]).expect("whole PCM frames");
    let mut out = [99_u16; 2];
    process(&mut voice, &mut out, &[event(0, Message::Trigger)]);
    assert_eq!(out, [32768; 2]);
}

#[cfg(feature = "packed-pcm")]
#[test]
fn rice_retrigger_resets_prediction_even_after_pcm_wrap() {
    // A short final group, k = 14. The first prediction after -32768
    // is -49152, so reaching +32767 requires modular reconstruction.
    let bytes = b"WGR1\x06\0\0\0\xe1\xff\xfd\xff\xf9\x00\x10\xff\xff\xff\xf8\x80\x04\0\0\0";
    let mut voice = Sampler::from_rice(bytes).expect("short group");
    assert_eq!(voice.next_frame(), 0);
    voice.trigger();
    assert_eq!(voice.next_frame(), i16::MIN);
    assert_eq!(voice.next_frame(), i16::MAX);
    let mut block = [99_i16; 8];
    process(&mut voice, &mut block, &[event(1, Message::Trigger)]);
    assert_eq!(block, [i16::MIN, i16::MIN, i16::MAX, i16::MIN, 1, 0, -1, 0]);
    assert!(!voice.is_active());
    voice.trigger();
    voice.stop();
    assert_eq!(voice.next_frame(), 0);
}

#[cfg(feature = "packed-pcm")]
#[test]
fn rice_limits_the_unary_prefix_and_stops_on_truncation() {
    // With k = 0 the longest legal code is 23 zeros and a one.
    // Folded value 23 maps to -12 with no remainder bits.
    let mut voice = Sampler::from_rice(b"WGR1\x01\0\0\0\0\0\0\x10\0\0\0").expect("24 bits");
    voice.trigger();
    assert_eq!(voice.next_frame(), -12);
    assert!(!voice.is_active());
    for stream in [
        b"WGR1\x01\0\0\0\0\0\0\x08\0\0\0".as_slice(),
        b"WGR1\x01\0\0\0\xf8\0\0\0",
    ] {
        let mut voice = Sampler::from_rice(stream).expect("valid header");
        voice.trigger();
        assert_eq!(voice.next_frame(), 0);
        assert!(!voice.is_active());
    }
    assert!(Sampler::from_rice(b"WGR1").is_none());
    assert!(Sampler::from_rice(b"PCM1\x01\0\0\0\0\0\0").is_none());
}

#[cfg(feature = "resample")]
#[test]
fn one_shot_keeps_recorded_duration_across_output_rates() {
    let samples = [0, 0, 40, 0, 80, 0, 120, 0];
    for (rate, expected) in [
        (4, &[0, 40, 80, 120][..]),
        (8, &[0, 20, 40, 60, 80, 100, 120, 60]),
        (2, &[0, 80]),
    ] {
        let mut voice = Sampler::from_pcm16le_at_rate(&samples, 4, rate).expect("valid PCM");
        voice.trigger();
        for &sample in expected {
            assert!(voice.is_active());
            assert_eq!(voice.next_frame(), sample);
        }
        assert!(!voice.is_active());
        voice.trigger();
        assert_eq!(voice.next_frame(), 0);
        voice.stop();
        assert_eq!(voice.next_frame(), 0);
    }
    assert!(Sampler::from_pcm16le_at_rate(&samples, 0, 0).is_none());
}
