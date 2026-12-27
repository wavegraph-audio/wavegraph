//! Exercise the USB reader with the same signed motion used by the mixer.

use super::*;
use wavegraph_core::sample::I24;

fn ready() -> Settings {
    let mut deck = Controls::new().decks[0];
    deck.usb = true;
    deck.usb_audio = State::Ready;
    deck
}

fn ramp(queue: &mut Queue, count: usize) {
    for i in 0..count {
        queue.append(&[[i16::try_from(i).expect("sample"); 2]]);
    }
}

#[test]
fn timed_controller_packets_reach_usb_audio_independently_of_panel_focus() {
    let mut session = crate::session::Session::default();
    let mut c = Controls::new();
    for i in 0..2 {
        assert!(c.load_usb(i));
        c.decks[i].usb_audio = State::Ready;
    }
    c.decks[0].playing = true;
    c.focus = 1;
    let mut q = Queue::new();
    ramp(&mut q, PREROLL);
    let mut out = Window::SILENT;
    let mut pcm = [[I24::SILENCE; 2]; OUTPUT_FRAMES];
    let packet = |s: &mut crate::session::Session, c: &mut Controls, packet, timestamp_ms| {
        let event = fm1_bluetooth::Received {
            packet,
            timestamp_ms,
            last_timestamp_ms: timestamp_ms,
        };
        s.timed(c, crate::Status::default(), event, 10);
    };

    // Hold A, move its top forward, then fine-position B in reverse.
    // The two wheels straddle the sender's 13-bit clock wrap.
    packet(&mut session, &mut c, [9, 0x91, 8, 127], 8186);
    q.pull(c.decks[0], &mut out);
    assert!(c.decks[0].hold && !out.active());
    packet(&mut session, &mut c, [11, 0xb1, 10, 1], 8187);
    packet(&mut session, &mut c, [11, 0xb2, 9, 127], 1);
    assert_eq!(
        c.decks.map(|d| (d.jog, d.jog_ms)),
        [(4, Some(8187)), (-1, Some(1))]
    );
    for _ in 0..3 {
        q.pull(c.decks[0], &mut out);
        out.render(&mut pcm);
        assert!(pcm[127][0].inner() > pcm[0][0].inner());
    }
    packet(&mut session, &mut c, [11, 0xb1, 10, 127], 4);
    q.pull(c.decks[0], &mut out);
    out.render(&mut pcm);
    assert!(pcm[127][0].inner() < pcm[0][0].inner());

    // Release restores the motor. A free rim tick bends an already
    // playing deck, and a lost link cancels all momentary controls.
    packet(&mut session, &mut c, [8, 0x81, 8, 0], 6);
    assert!(!c.decks[0].hold && c.decks[0].playing);
    packet(&mut session, &mut c, [11, 0xb1, 9, 1], 7);
    assert_eq!(c.decks[0].bend, 12);
    packet(&mut session, &mut c, [9, 0x92, 8, 127], 8);
    session.gap(&mut c);
    assert!(
        c.decks
            .iter()
            .all(|d| !d.hold && d.bend == 0 && d.jog_ms.is_none())
    );
    assert!(c.decks[0].playing && !c.decks[1].playing);
}

#[test]
fn moving_b_tempo_preserves_both_playing_decks_and_fractional_positions() {
    let mut session = crate::session::Session::default();
    let mut c = Controls::new();
    let mut queues = [Queue::new(), Queue::new()];
    for (i, q) in queues.iter_mut().enumerate() {
        assert!(c.load_usb(i));
        c.decks[i].usb_audio = State::Ready;
        c.decks[i].playing = true;
        ramp(q, PREROLL);
    }
    let revisions = c.decks.map(|d| d.cue);
    let mut position = [0_i32; 2];
    let mut out = Window::SILENT;
    let mut pcm = [[I24::SILENCE; 2]; OUTPUT_FRAMES];

    // Pick up B at center, set +2.0%, then replay the three CCs from
    // HOME in arrival order. Three DAC blocks take about 8.7 ms.
    for (timestamp_ms, value, pitch) in [
        (0, 64, 0),
        (9, 48, 20),
        (17, 0x2c, 25),
        (26, 0x2d, 24),
        (35, 0x2e, 23),
    ] {
        let event = fm1_bluetooth::Received {
            packet: [11, 0xb2, 8, value],
            timestamp_ms,
            last_timestamp_ms: timestamp_ms,
        };
        session.timed(
            &mut c,
            crate::Status::default(),
            event,
            u32::from(timestamp_ms) / 10,
        );
        assert_eq!(c.decks.map(|d| d.pitch), [0, pitch]);
        assert_eq!(c.decks.map(|d| d.cue), revisions);

        for _ in 0..3 {
            for (i, q) in queues.iter_mut().enumerate() {
                q.pull(c.decks[i], &mut out);
                assert!(out.active() && !out.starved);
                assert_eq!(out.phase, position[i] & 0xffff);
                out.render(&mut pcm);

                // At 44.1 kHz unity is 65510 Q16 frames per DAC frame.
                // The ramp rises by one PCM16 unit per source frame, so
                // converting the absolute Q16 cursor to PCM24 drops 8 bits.
                let speed = if i == 0 {
                    1000
                } else {
                    1000 + i32::from(pitch)
                };
                let step = (65510 * speed + 500) / 1000;
                for [sample, right] in pcm {
                    assert_eq!(sample, right);
                    let expected = position[i] >> 8;
                    #[cfg(not(feature = "phase-fir"))]
                    assert_eq!(sample.inner(), expected);
                    // The quantized tap row has unity DC gain, but its
                    // first moment can move this unit ramp by a few
                    // Q23 units. Check the cursor exactly below.
                    #[cfg(feature = "phase-fir")]
                    assert!(sample.inner().abs_diff(expected) <= 4);
                    position[i] += step;
                }
                let frame = u32::try_from(position[i] >> 16).expect("forward");
                assert_eq!(
                    (q.consumed, out.frame, q.phase),
                    (frame, frame, position[i] & 0xffff)
                );
                assert_eq!(usize::try_from(frame).expect("position") + q.len, PREROLL);
            }
        }
    }
}

#[test]
fn a_held_platter_stops_the_motor_and_scratches_both_rates_across_wrap() {
    for rate48 in [false, true] {
        let mut q = Queue::new();
        q.trace.rate48 = rate48;
        q.first = CAPACITY - 15;
        ramp(&mut q, PREROLL);
        let mut deck = ready();
        deck.playing = true;
        deck.hold = true;
        let mut out = Window::SILENT;
        q.pull(deck, &mut out);
        assert!(!out.active());
        assert_eq!(q.consumed, 0);

        // One top tick is 1/248 of a 1.8-second revolution. With no
        // sender timestamp it takes two blocks plus the final ramp.
        let mut samples = [[I24::SILENCE; 2]; OUTPUT_FRAMES];
        for jog in [4, 0] {
            deck.jog = jog;
            for _ in 0..3 {
                q.pull(deck, &mut out);
                out.render(&mut samples);
                let (distance, fast) = out.travel().expect("scratch");
                assert_eq!(fast, rate48);
                assert_eq!(distance > 0, jog == 4);
                assert_eq!(samples[127][0].inner() > samples[0][0].inner(), jog == 4);
                assert_eq!(
                    usize::try_from(q.consumed).expect("position") + q.len,
                    PREROLL
                );
                assert_eq!(q.trace.head, q.consumed / 64);
            }
            q.pull(deck, &mut out);
            assert!(!out.active() && !out.starved);
            assert_eq!(out.travel(), None);
            if jog == 4 {
                assert_eq!(q.consumed, if rate48 { 348 } else { 320 });
            }
        }
        assert_eq!(
            (q.consumed, q.phase, q.history, q.first),
            (0, 0, 0, CAPACITY - 15)
        );
        deck.hold = false;
        q.pull(deck, &mut out);
        assert!(out.active());
        assert_eq!(out.travel(), None);
        assert_eq!(out.step, if rate48 { 71303 } else { 65510 });
    }
}

#[test]
fn a_late_reverse_fill_cannot_replay_a_cancelled_stroke() {
    let blocked = || {
        let mut q = Queue::new();
        q.position(30_000);
        ramp(&mut q, PREROLL);
        let mut d = ready();
        d.hold = true;
        d.playing = true;
        d.jog = -4;
        let mut out = Window::SILENT;
        for _ in 0..3 {
            q.pull(d, &mut out);
            assert!(!out.active() && !out.starved);
        }
        assert!(q.backspin.missing > 0);
        assert_eq!(travel_rate(&d, q.backspin), -2000);
        (q, d, out)
    };

    let (mut q, mut d, mut out) = blocked();
    d.hold = false;
    assert_eq!(travel_rate(&d, q.backspin), 1000);
    q.history = HISTORY;
    q.pull(d, &mut out);
    assert!(out.step > 0 && out.frame > 30_000);
    assert_eq!(q.backspin.missing, 0);

    let (mut q, mut d, mut out) = blocked();
    d.jog = 0;
    q.history = HISTORY;
    for _ in 0..3 {
        let head = q.consumed;
        q.pull(d, &mut out);
        assert!(q.consumed > head);
        assert_eq!(q.backspin.missing, 0);
    }

    let (mut q, d, mut out) = blocked();
    for _ in 0..14 {
        q.pull(d, &mut out);
    }
    q.history = HISTORY;
    q.pull(d, &mut out);
    assert_eq!(travel_rate(&d, q.backspin), 0);
    assert!(!out.active());
    assert_eq!(q.consumed, 30_000);
}

#[test]
fn shifted_search_stops_at_the_playable_end_of_a_wrapped_ring() {
    let mut q = Queue::new();
    q.position(70_000);
    q.first = CAPACITY - 17;
    assert_eq!(q.search_last(false), None);
    ramp(&mut q, PREROLL + 100);
    let end = q.producer();
    assert_eq!(q.search_last(false), Some(end - 1));
    q.trace.frames = end - 10;
    assert_eq!(q.search_last(false), Some(end - 11));
    q.trace.frames = 0;
    assert_eq!(q.search_last(true), Some(70_100));
    // The last rolling target keeps a full lead for immediate playback.
    assert!(q.recall(70_100));
    let mut d = ready();
    d.playing = true;
    let mut out = Window::SILENT;
    q.pull(d, &mut out);
    assert!(out.active() && !out.starved);
    assert_eq!(q.search_last(true), None);
    assert_eq!(q.trace.frames, 0);
    q.eof = true;
    assert_eq!(q.search_last(true), Some(end - 1));
    assert!(q.recall(end - 1));
    assert_eq!(q.len, 1);
    assert_eq!(q.producer(), end);
}

#[test]
fn mp3_history_returns_borrowed_space_before_the_next_read() {
    let mut q = Queue::new();
    q.decoder = Decoder::Mp3;
    q.history = HISTORY;
    q.position(u32::try_from(HISTORY).expect("history"));
    q.len = CAPACITY - HISTORY;
    let mut d = ready();
    d.playing = true;
    let mut out = Window::SILENT;
    q.pull(d, &mut out);
    assert!(q.history > HISTORY && !q.reserve(FRAME));
    for _ in 0..10 {
        q.pull(d, &mut out);
    }
    assert!(q.reserve(FRAME));
    assert!(q.history >= HISTORY);
    assert_eq!(q.free(), FRAME);
    d.hold = true;
    d.jog = -4;
    q.pull(d, &mut out);
    q.append(&[[0; 2]; FRAME]);
    assert!(q.history + q.len <= CAPACITY);
}

#[test]
fn flac_history_borrows_only_space_waiting_for_the_next_whole_packet() {
    let mut q = Queue::new();
    q.decoder = Decoder::Flac;
    q.history = HISTORY;
    q.consumed = u32::try_from(HISTORY).expect("ring");
    q.len = CAPACITY - HISTORY;
    let mut deck = ready();
    deck.playing = true;
    let mut out = Window::SILENT;
    for _ in 0..10 {
        q.pull(deck, &mut out);
        assert!(out.active());
        assert!(!q.reserve(4096));
    }
    // Keep the entire arc while a forward read would cost some of
    // the guaranteed history. No extra audio buffer is required.
    assert!(q.history > HISTORY + 1200);
    assert_eq!(q.free(), 0);
    for _ in 0..25 {
        q.pull(deck, &mut out);
    }
    assert!(q.reserve(4096));
    assert!(q.history >= HISTORY);
    assert!(q.free() >= 4096);
    deck.scrub = -1;
    q.pull(deck, &mut out);
    assert!(q.free() >= 4096);
    q.append(&[[0; 2]; 4096]);
    assert!(q.len + q.history <= CAPACITY);
}

#[test]
fn paused_scrub_clamps_at_the_oldest_sample_and_preserves_a_pending_read() {
    let mut q = Queue::new();
    q.first = CAPACITY - 1;
    ramp(&mut q, CAPACITY - BLOCK);
    let mut d = ready();
    d.scrub = -1;
    let mut out = Window::SILENT;
    q.pull(d, &mut out);
    assert!(!out.active() && !out.starved);

    // Fill all history, then simulate a FLAC read pending while the
    // audio interrupt goes backward to the oldest frame in the ring.
    d.scrub = 1;
    for _ in 0..40 {
        q.pull(d, &mut out);
    }
    assert_eq!(q.history, HISTORY);
    let oldest = usize::try_from(q.consumed).expect("position") - HISTORY;
    let free = q.free();
    assert!(free >= BLOCK);
    d.scrub = -1;
    for _ in 0..42 {
        q.pull(d, &mut out);
        assert_eq!(q.free(), free);
        assert_eq!(
            usize::try_from(q.consumed).expect("position") + q.len,
            CAPACITY - BLOCK
        );
    }
    assert!(!out.active() && !out.starved);
    assert_eq!((q.phase, q.history), (0, 0));
    assert_eq!(usize::try_from(q.consumed).expect("position"), oldest);
    q.append(&[[i16::MIN; 2]; BLOCK]);
    assert_eq!(q.free(), free - BLOCK);
    assert_eq!(
        q.pcm[q.first],
        [i16::try_from(oldest).expect("first retained sample"); 2]
    );
    d.scrub = 1;
    q.pull(d, &mut out);
    let mut samples = [[I24::SILENCE; 2]; OUTPUT_FRAMES];
    out.render(&mut samples);
    assert_eq!(
        samples[0][0].inner(),
        i32::try_from(oldest).expect("oldest") << 8
    );
}

#[test]
fn backward_audio_survives_starvation_without_bypassing_motor_preroll() {
    let mut q = Queue::new();
    ramp(&mut q, 280);
    let mut d = ready();
    d.playing = true;
    let mut out = Window::SILENT;
    q.pull(d, &mut out);
    q.pull(d, &mut out);
    let marker = (q.consumed, q.phase);
    q.pull(d, &mut out);
    assert!(out.starved && !out.active());
    assert_eq!((q.consumed, q.phase), marker);
    d.scrub = -1;
    q.pull(d, &mut out);
    assert!(out.active() && !out.starved);
    let mut samples = [[I24::SILENCE; 2]; OUTPUT_FRAMES];
    out.render(&mut samples);
    assert!(samples[0][0].inner() > samples[127][0].inner());
    let marker = (q.consumed, q.phase);
    d.scrub = 0;
    q.pull(d, &mut out);
    assert!(out.starved && !out.active());
    assert_eq!((q.consumed, q.phase), marker);
    q.append(&[[7; 2]; PREROLL]);
    q.pull(d, &mut out);
    assert!(!out.starved && out.active());
    assert_eq!(out.phase, marker.1);
}

#[cfg(feature = "phase-fir")]
#[test]
fn fir_tracks_a_wrapped_ring_in_both_directions_without_reading_stale_guards() {
    use fm1_audio::resample::FractionalDelay;

    for (rate48, bank) in [
        (false, FractionalDelay::Hz44100),
        (true, FractionalDelay::Hz48000),
    ] {
        let mut q = Queue::new();
        q.trace.rate48 = rate48;
        q.first = CAPACITY - 521;
        let signal = core::array::from_fn::<_, 1024, _>(|i| {
            let p = i16::try_from(i).expect("source");
            [p.wrapping_mul(19391), p.wrapping_mul(-7117)]
        });
        q.append(&signal);
        let mut d = ready();
        let mut out = Window::SILENT;
        let mut samples = [[I24::SILENCE; 2]; OUTPUT_FRAMES];

        // Tap 31 straddles the ring wrap. The same Q16 index must
        // produce the same sample however we arrive there.
        for direction in [-1, 1] {
            assert!(q.recall(512));
            q.phase = 65535;
            d.scrub = direction;
            q.pull(d, &mut out);
            out.render(&mut samples);
            assert!(!out.starved);
            assert_eq!(out.change, 0);
            let mut position = (512 << 16) + 65535;
            for sample in samples {
                let center = usize::try_from(position >> 16).expect("source frame");
                let window = &signal[center - GUARD..];
                let phase = u16::try_from(position & 0xffff).expect("phase");
                let expected = core::array::from_fn(|ch| {
                    let lane = core::array::from_fn(|i| window[i][ch]);
                    I24::from_pcm_i32(bank.interpolate(&lane, phase))
                });
                assert_eq!(sample, expected);
                position += out.step;
            }
            assert_eq!(q.phase, position & 0xffff);
            assert_eq!(q.consumed, u32::try_from(position >> 16).expect("head"));
        }

        // Reuse the same window for a very short file. No tap from
        // the preceding ring may leak through either side of the tail.
        q.rewind();
        q.append(&[[0; 2]; 9]);
        q.eof = true;
        d.scrub = 1;
        q.pull(d, &mut out);
        assert!(out.active() && !out.starved);
        out.render(&mut samples);
        assert_eq!(samples, [[I24::SILENCE; 2]; OUTPUT_FRAMES]);
    }
}

#[test]
fn extreme_reversals_are_bounded_and_cue_drops_residual_motion() {
    let mut q = Queue::new();
    q.trace.rate48 = true;
    q.phase = 65535;
    ramp(&mut q, PREROLL);
    let mut d = ready();
    let mut out = Window::SILENT;
    let mut samples = [[I24::SILENCE; 2]; OUTPUT_FRAMES];
    d.jog = i32::MAX;
    for _ in 0..2 {
        q.pull(d, &mut out);
        out.render(&mut samples);
    }
    assert_eq!(out.travel(), Some((256 << 16, true)));
    d.jog = 0;
    q.pull(d, &mut out);
    out.render(&mut samples);
    assert!(out.active());
    assert_eq!(out.travel(), Some((0, true)));
    assert!(samples[64][0].inner() > samples[0][0].inner());
    assert!(samples[64][0].inner() > samples[127][0].inner());
    q.pull(d, &mut out);
    out.render(&mut samples);
    assert_eq!(out.travel(), Some((-(256 << 16), true)));
    q.rewind();
    q.append(&[[1; 2]; PREROLL]);
    q.pull(d, &mut out);
    assert!(!out.active() && !out.starved);
    assert_eq!((q.consumed, q.history, q.phase), (0, 0, 0));
}
