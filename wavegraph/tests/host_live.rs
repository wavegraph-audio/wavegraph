//! Compare submitted stereo PCM and live state through the public host API.
#![cfg(feature = "phrases")]
#![cfg(any(unix, windows))]

use std::io;
use wavegraph::{
    Beat, BeatDuration, Channel, MidiCommand, OutputMode, Phrase, Session, compile, live::When,
};

const PAIR: &str = "node bass tb303 instance=tb303.1 ch=1 steps=-
node guide tb303 instance=tb303.2 ch=2 steps=-
output left bass.out
output right guide.out";

fn bar(pitch: u8) -> Phrase {
    let length = BeatDuration::whole(4);
    Phrase::new(length)
        .accent(Beat::ZERO, pitch, length)
        .expect("one sustained note")
}

#[track_caller]
fn compare_channels(session: &mut Session) -> io::Result<bool> {
    let (block, _) = session.render_block()?;
    assert!(block.iter().all(|[left, right]| left == right));
    Ok(block.iter().any(|[left, _]| *left != 0))
}

#[test]
fn replacing_one_instance_matches_an_uninterrupted_two_bar_phrase() -> io::Result<()> {
    let a = bar(36);
    let b = bar(43);
    let both = a.then(&b).map_err(io::Error::other)?;

    // The new bar begins at ceil(44,100 * 240 / bpm). At 120 BPM that
    // is 88,200 = 689 * 128 + 8. At 256 BPM the target is 41,343.75,
    // so the change belongs to the first sample of block 323.
    for (bpm, boundary) in [(120, 689), (256, 323)] {
        let mut session = Session::new(compile(PAIR)?, bpm, OutputMode::Headless)?;
        let control = session.control().clone();
        let first = control.launch_loop("bass", &a, When::Now)?;
        control.launch_loop("guide", &both, When::Now)?;
        assert!(control.loop_status("bass")?.active.is_none());
        assert!(compare_channels(&mut session)?);

        let next = control.launch_loop("tb303.1", &b, When::Bar)?;
        assert_ne!(first, next);
        for _ in 1..boundary {
            compare_channels(&mut session)?;
        }
        let queued = control.loop_status("bass")?;
        assert_eq!(queued.active, Some(first));
        assert_eq!(queued.pending, Some((When::Bar, Some(next))));
        assert!(compare_channels(&mut session)?);
        let applied = control.loop_status("bass")?;
        assert_eq!(applied.active, Some(next));
        assert_eq!(applied.pending, None);
        for _ in 0..8 {
            compare_channels(&mut session)?;
        }
    }
    Ok(())
}

#[test]
fn stopping_a_loop_preserves_a_key_also_held_by_hand() -> io::Result<()> {
    let mut session = Session::new(compile(PAIR)?, 120, OutputMode::Headless)?;
    let control = session.control().clone();
    let strike = |channel| MidiCommand::NoteOn {
        channel,
        note: 36,
        velocity: 127,
    };
    control.launch_loop("bass", &bar(36), When::Now)?;
    control.send(strike(Channel::new(2)?))?;
    assert!(compare_channels(&mut session)?);

    // The right voice has only a manual gate. The left must neither
    // retrigger on the second claim nor release until the last owner does.
    control.send(strike(Channel::new(1)?))?;
    control.stop_loop("bass", When::Now)?;
    for _ in 0..8 {
        assert!(compare_channels(&mut session)?);
    }
    for channel in [1, 2] {
        control.send(MidiCommand::NoteOff {
            channel: Channel::new(channel)?,
            note: 36,
        })?;
    }
    for _ in 0..8 {
        compare_channels(&mut session)?;
    }
    Ok(())
}

#[test]
fn failed_and_cancelled_edits_leave_the_active_part_intact() -> io::Result<()> {
    let mut session = Session::new(compile(PAIR)?, 120, OutputMode::Headless)?;
    let c = session.control().clone();
    let first = c.launch_loop("bass", &bar(36), When::Now)?;
    session.render_block()?;
    let next = c.launch_loop("bass", &bar(43), When::Bar)?;
    let empty = Phrase::new(BeatDuration::ZERO);
    assert!(c.launch_loop("bass", &empty, When::Now).is_err());
    session.render_block()?;
    assert_eq!(
        c.loop_status("bass")?.pending,
        Some((When::Bar, Some(next)))
    );

    // Offline rendering only drains the queue when asked for a block.
    // Fill it, check backpressure, and retry the stop after submission.
    let full = (0..256)
        .find_map(|_| c.cancel_loop("bass").err())
        .expect("bounded command queue");
    assert_eq!(full.kind(), io::ErrorKind::WouldBlock);
    let err = c.stop_loop("bass", When::Now).expect_err("queue full");
    assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
    session.render_block()?;
    let state = c.loop_status("bass")?;
    assert_eq!(state.pending, None);
    assert_eq!(state.active, Some(first));
    c.stop_loop("bass", When::Now)?;
    session.render_block()?;
    assert_eq!(c.loop_status("bass")?.active, None);
    Ok(())
}

#[test]
fn a_live_rest_masks_the_pattern_until_the_requested_beat() -> io::Result<()> {
    let patch = compile(
        "node bass tb303 steps=36!,-,-,-,43!\noutput left bass.out\noutput right bass.out",
    )?;
    let mut session = Session::new(patch, 256, OutputMode::Headless)?;
    let rest = Phrase::new(BeatDuration::whole(4));
    session.control().launch_loop("bass", &rest, When::Now)?;
    assert!(!compare_channels(&mut session)?);
    session.control().stop_loop("bass", When::Beat)?;

    // At 256 BPM, the next quarter note first sounds at
    // ceil(44,100 * 60 / 256) = 10,336 = 80 * 128 + 96.
    for _ in 1..80 {
        assert!(!compare_channels(&mut session)?);
    }
    let (block, _) = session.render_block()?;
    assert!(block[..96].iter().all(|frame| *frame == [0; 2]));
    assert!(block[96..].iter().any(|frame| frame[0] != 0));
    Ok(())
}

#[test]
fn pending_launch_follows_the_editor_tempo_and_freezes_on_pause() -> io::Result<()> {
    let (mut session, mut editor) =
        Session::with_editor(compile(PAIR)?, 120, OutputMode::Headless)?;
    let c = session.control().clone();
    editor.toggle_transport()?;
    let first = c.launch_loop("bass", &bar(36), When::Now)?;
    session.render_block()?;
    let next = c.launch_loop("bass", &bar(43), When::Beat)?;
    editor.set_paused(true)?;
    editor.set_tempo(240)?;
    for _ in 0..100 {
        session.render_block()?;
    }
    assert_eq!(
        c.loop_status("bass")?.pending,
        Some((When::Beat, Some(next)))
    );

    // One block at 120 BPM consumed 128 of the beat's 22,050 frames.
    // Doubling tempo leaves (22,050 - 128) / 2 = 85 * 128 + 81 frames.
    editor.set_paused(false)?;
    for _ in 0..85 {
        session.render_block()?;
    }
    assert_eq!(c.loop_status("bass")?.active, Some(first));
    session.render_block()?;
    assert_eq!(c.loop_status("bass")?.active, Some(next));
    c.stop_loop("bass", When::Bar)?;
    session.render_block()?;
    assert_eq!(c.loop_status("bass")?.pending, Some((When::Bar, None)));
    c.send(MidiCommand::Stop)?;
    session.render_block()?;
    let stopped = c.loop_status("bass")?;
    assert_eq!(stopped.active, None);
    assert_eq!(stopped.pending, None);
    Ok(())
}

#[test]
fn dense_or_subsample_cycles_cannot_displace_an_armed_loop() -> io::Result<()> {
    let (mut session, editor) = Session::with_editor(compile(PAIR)?, 300, OutputMode::Headless)?;
    let control = session.control().clone();
    let first = control.launch_loop("bass", &bar(36), When::Bar)?;
    session.render_block()?;
    assert_eq!(
        control.loop_status("bass")?.pending,
        Some((When::Bar, Some(first)))
    );

    let short =
        |denominator| BeatDuration::new(1, denominator).ok_or_else(|| io::Error::other("duration"));
    let burst = (0..65)
        .try_fold(Phrase::new(BeatDuration::whole(1)), |p, v| {
            p.control(Beat::ZERO, 74, v)
        })
        .map_err(io::Error::other)?;
    let rapid = Phrase::new(short(8820)?)
        .control(Beat::ZERO, 74, 80)
        .map_err(io::Error::other)?;
    for rejected in [Phrase::new(short(8821)?), burst, rapid] {
        let err = control
            .launch_loop("bass", &rejected, When::Now)
            .expect_err("exceeds the event budget");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }
    editor.toggle_transport()?;
    let (block, _) = session.render_block()?;
    assert!(block.iter().any(|[left, _]| *left != 0));
    assert_eq!(control.loop_status("bass")?.active, Some(first));
    drop(session);
    let err = control
        .launch_loop("bass", &bar(43), When::Now)
        .expect_err("session closed");
    assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    Ok(())
}

#[test]
fn clip_automation_reaches_the_bound_strip_without_a_pattern_bank() -> io::Result<()> {
    // Send the same 303 into two strips. Only the strip assigned to
    // the instrument may respond to the loop's saturator automation.
    let patch = compile(
        "node bass tb303 track=1 instance=tb303.1 strip=own mix=desk.c
node other strip slot1=saturator
node own strip slot1=saturator
connect tb303.1.out own.in
connect tb303.1.out own.key
connect tb303.1.out other.in
connect tb303.1.out other.key
node desk mixer4
connect other.out desk.a
connect other.out desk.b
connect own.out desk.c
connect other.out desk.d
output left own.out
output right other.out",
    )?;
    let mut reference = Session::new(patch.clone(), 300, OutputMode::Headless)?;
    let mut session = Session::new(patch, 300, OutputMode::Headless)?;
    let control = session.control().clone();
    let riff = bar(48)
        .control(
            Beat::new(1, 32).ok_or_else(|| io::Error::other("tick"))?,
            20,
            127,
        )
        .map_err(io::Error::other)?;
    control.launch_loop("bass", &riff, When::Now)?;
    assert!(compare_channels(&mut session)?);
    assert!(compare_channels(&mut session)?);
    // One tick at 300 BPM takes 275.625 frames. The first sample with
    // automation is frame 276, or offset 20 of the third block.
    let (block, _) = session.render_block()?;
    assert!(block[..20].iter().all(|[l, r]| l == r));
    assert!(block[20..].iter().any(|[l, r]| l != r));
    // Both strips have processing history. Compare the replacement with
    // explicitly resetting CC20 on an identical rack at the same sample.
    reference.control().launch_loop("bass", &riff, When::Now)?;
    for _ in 0..3 {
        reference.render_block()?;
    }
    let reset = bar(48)
        .control(Beat::ZERO, 20, 0)
        .map_err(io::Error::other)?;
    reference.control().launch_loop("bass", &reset, When::Now)?;
    control.launch_loop("bass", &bar(48), When::Now)?;
    for _ in 0..4 {
        assert_eq!(session.render_block()?.0, reference.render_block()?.0);
    }
    Ok(())
}

#[test]
fn cancelling_after_play_restarts_the_active_loop_at_beat_zero() -> io::Result<()> {
    let mut session = Session::new(compile(PAIR)?, 120, OutputMode::Headless)?;
    let c = session.control().clone();
    let first = c.launch_loop("bass", &bar(36), When::Now)?;
    c.launch_loop("guide", &bar(36), When::Now)?;
    assert!(compare_channels(&mut session)?);

    // Play and Cancel can reach the worker in one batch. Only an armed
    // replacement should be cancelled. Both loops must restart together.
    c.launch_loop("bass", &bar(43), When::Bar)?;
    c.send(MidiCommand::Play)?;
    c.cancel_loop("bass")?;
    c.cancel_loop("guide")?;
    assert!(compare_channels(&mut session)?);
    assert_eq!(c.loop_status("bass")?.active, Some(first));
    assert_eq!(c.loop_status("bass")?.pending, None);
    Ok(())
}
