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
        queue.append(&[i16::try_from(i).expect("sample")]);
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
    let mut pcm = [I24::SILENCE; OUTPUT_FRAMES];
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
        assert!(pcm[127].inner() > pcm[0].inner());
    }
    packet(&mut session, &mut c, [11, 0xb1, 10, 127], 4);
    q.pull(c.decks[0], &mut out);
    out.render(&mut pcm);
    assert!(pcm[127].inner() < pcm[0].inner());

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
        let mut samples = [I24::SILENCE; OUTPUT_FRAMES];
        for jog in [4, 0] {
            deck.jog = jog;
            for _ in 0..3 {
                q.pull(deck, &mut out);
                out.render(&mut samples);
                let (distance, fast) = out.travel().expect("scratch");
                assert_eq!(fast, rate48);
                assert_eq!(distance > 0, jog == 4);
                assert_eq!(samples[127].inner() > samples[0].inner(), jog == 4);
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
    q.append(&[i16::MIN; BLOCK]);
    assert_eq!(q.free(), free - BLOCK);
    assert_eq!(
        q.pcm[q.first],
        i16::try_from(oldest).expect("first retained sample")
    );
    d.scrub = 1;
    q.pull(d, &mut out);
    let mut samples = [I24::SILENCE; OUTPUT_FRAMES];
    out.render(&mut samples);
    assert_eq!(
        samples[0].inner(),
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
    let mut samples = [I24::SILENCE; OUTPUT_FRAMES];
    out.render(&mut samples);
    assert!(samples[0].inner() > samples[127].inner());
    let marker = (q.consumed, q.phase);
    d.scrub = 0;
    q.pull(d, &mut out);
    assert!(out.starved && !out.active());
    assert_eq!((q.consumed, q.phase), marker);
    q.append(&[7; PREROLL]);
    q.pull(d, &mut out);
    assert!(!out.starved && out.active());
    assert_eq!(out.phase, marker.1);
}

#[test]
fn extreme_reversals_are_bounded_and_cue_drops_residual_motion() {
    let mut q = Queue::new();
    q.trace.rate48 = true;
    q.phase = 65535;
    ramp(&mut q, PREROLL);
    let mut d = ready();
    let mut out = Window::SILENT;
    let mut samples = [I24::SILENCE; OUTPUT_FRAMES];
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
    assert!(samples[64].inner() > samples[0].inner());
    assert!(samples[64].inner() > samples[127].inner());
    q.pull(d, &mut out);
    out.render(&mut samples);
    assert_eq!(out.travel(), Some((-(256 << 16), true)));
    q.rewind();
    q.append(&[1; PREROLL]);
    q.pull(d, &mut out);
    assert!(!out.active() && !out.starved);
    assert_eq!((q.consumed, q.history, q.phase), (0, 0, 0));
}
