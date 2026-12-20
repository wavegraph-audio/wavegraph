#![allow(clippy::arithmetic_side_effects, reason = "Bounded test fixtures.")]

use super::*;

fn beat(n: u32, d: u32) -> Beat {
    Beat::new(n, d).expect("positive denominator")
}

fn clock(rate: u32, denominator: u32, bpm: u16) -> Clock {
    let mut clock = Clock::new(rate, denominator);
    clock.set_tempo(bpm);
    clock
}

#[test]
fn triplets_match_absolute_time_across_block_sizes_and_sample_rates() {
    const COUNT: usize = 3 * 1024 + 1;
    let events: [_; COUNT] = core::array::from_fn(|i| {
        let n = u32::try_from(i).expect("small event index");
        Timed::new(beat(n, 3), n)
    });

    for (rate, den, bpm) in [(44_100, 1, 122), (24_000_000, 544, 137), (1000, 1, 300)] {
        for block in [128, 257, 16_384] {
            let mut player = Scheduler::new(clock(rate, den, bpm), &events).expect("in order");
            let mut start = 0;
            let mut expected = 0;
            while !player.remaining().is_empty() {
                player.render(block, |frame, group| {
                    // Event n is n/3 beats from the start. Compute its frame
                    // directly from seconds per beat, independently of ticks.
                    let n = group[0].value;
                    let reference = (u64::from(n) * 60 * u64::from(rate))
                        .div_ceil(3 * u64::from(bpm) * u64::from(den));
                    assert_eq!(n, expected);
                    assert_eq!(group.len(), 1);
                    assert!(frame < block);
                    assert_eq!(start + frame as u64, reference);
                    expected += 1;
                });
                start += block as u64;
            }
            assert_eq!(expected, 3073);
        }
    }
}

#[test]
fn tempo_change_keeps_partial_tick_and_retimes_the_next_event() {
    let events = [Timed::new(beat(1, 3), 'a'), Timed::new(Beat::whole(1), 'b')];
    let mut player = Scheduler::new(clock(44_100, 1, 120), &events).expect("ordered");
    // At 120 BPM these would land at 7350 and 22050. Slow down after
    // 5001 frames. Only the remaining distances double at 60 BPM.
    player.render(5001, |_, _| unreachable!());
    player.set_tempo(60);
    let mut seen = [0; 2];
    let mut count = 0;
    player.render(35_000, |frame, _| {
        seen[count] = frame;
        count += 1;
    });
    assert_eq!(seen, [2 * (7350 - 5001), 2 * (22050 - 5001)]);
    assert!(player.remaining().is_empty());

    player.restart();
    player.render(14_700, |_, _| unreachable!());
    player.set_tempo(200);
    player.render(0, |_, _| unreachable!());
    player.render(1, |frame, group| {
        assert_eq!(frame, 0);
        assert_eq!(group, &events[..1]);
    });
    assert_eq!(player.remaining(), &events[1..]);
}

#[test]
fn simultaneous_and_subsample_events_form_one_ordered_group_across_a_tick() {
    // At 200 frames/beat the first tick crosses at 6.25 frames. The
    // positions 6.2, 6.25 and 6.6 all belong to the sample at frame 7.
    let events = [
        Timed::new(Beat::ZERO, 1),
        Timed::new(beat(31, 1000), 2),
        Timed::new(beat(1, 32), 4),
        Timed::new(beat(1, 32), 3),
        Timed::new(beat(33, 1000), 5),
        Timed::new(beat(1, 25), 6),
    ];
    let mut player = Scheduler::new(clock(1000, 1, 300), &events).expect("ordered");
    let mut groups = 0;
    player.render(8, |offset, group| {
        match groups {
            0 => assert_eq!((offset, group), (0, &events[..1])),
            1 => assert_eq!((offset, group), (7, &events[1..5])),
            _ => unreachable!(),
        }
        groups += 1;
    });
    assert_eq!(groups, 2);
    assert_eq!(player.remaining(), &events[5..]);
    player.render(1, |frame, group| {
        assert_eq!((frame, group), (0, &events[5..]))
    });
    assert!(player.remaining().is_empty());
}

#[test]
fn validate_order_before_playback_even_when_times_round_to_the_same_frame() {
    let events = [
        Timed::new(Beat::ZERO, ()),
        Timed::new(beat(1, 31), ()),
        Timed::new(beat(1, 32), ()),
    ];
    let clock = clock(1000, 1, 300);
    assert_eq!(
        Scheduler::new(clock, &events).expect_err("backwards"),
        ScheduleError::OutOfOrder { index: 2 }
    );
    let mut empty = Scheduler::<()>::new(clock, &[]).expect("empty");
    empty.render(128, |_, _| unreachable!());
}

#[test]
fn insufficient_storage_preserves_the_entire_block_including_releases() {
    let events = [
        Timed::new(Beat::ZERO, 'a'),
        Timed::new(beat(1, 2), 'b'),
        Timed::new(beat(1, 2), 'c'),
        Timed::new(Beat::whole(1), 'd'),
    ];
    let mut player = Scheduler::new(clock(1000, 1, 300), &events).expect("ordered");
    let blank = Event {
        frame: 0,
        port: 0,
        message: '-',
    };
    let mut slots = [blank; 2];
    assert_eq!(
        player.render_into(128, 3, &mut slots),
        Err(ScheduleError::BufferTooSmall { required: 3 })
    );
    assert_eq!(slots, [blank; 2]);
    assert_eq!(player.remaining(), &events);
    let mut slots = [blank; 3];
    let block = player.render_into(128, 3, &mut slots).expect("retry");
    assert_eq!(block.len(), 3);
    assert_eq!(
        slots.map(|e| (e.frame, e.port, e.message)),
        [(0, 3, 'a'), (100, 3, 'b'), (100, 3, 'c')]
    );
    let block = player.render_into(128, 3, &mut slots).expect("last");
    assert_eq!(block.len(), 1);
    assert_eq!((block[0].frame, block[0].message), (72, 'd'));
}

#[test]
fn a_dense_boundary_group_can_be_retried_without_replaying_earlier_frames() {
    let burst = [Timed::new(beat(1, 3), 42); 256];
    let mut player = Scheduler::new(clock(44_100, 1, 120), &burst).expect("ordered");
    let blank = Event {
        frame: 0,
        port: 0,
        message: 0,
    };
    let mut slots = [blank; 256];

    // The burst lands on frame 7350, just outside this block. Neither the
    // preceding span nor an empty render consumes any of its events.
    assert_eq!(player.render_into(7350, 0, &mut []), Ok(&[][..]));
    assert_eq!(player.render_into(0, 0, &mut []), Ok(&[][..]));
    assert_eq!(
        player.render_into(1, 0, &mut slots[..255]),
        Err(ScheduleError::BufferTooSmall { required: 256 })
    );
    let block = player
        .render_into(1, 0, &mut slots)
        .expect("complete burst");
    assert_eq!(block.len(), 256);
    assert!(block.iter().all(|e| e.frame == 0 && e.message == 42));
    assert!(player.remaining().is_empty());
}

#[test]
fn capacity_preview_agrees_with_the_clock_at_extreme_offsets() {
    let events = [Timed::new(Beat::whole(u32::MAX), ())];
    let mut player = Scheduler::new(clock(24_000_000, 544, 137), &events).expect("ordered");
    let initial = 5001 * u128::from(player.clock.increment());
    player.render(5001, |_, _| unreachable!());
    player.set_tempo(299);

    // Accumulate both tempos in one wide product sum. On a 64-bit host the
    // last span alone would overflow a u64 when multiplied by the increment.
    let (_, threshold) = player.clock.phase();
    for offset in [0, 1, 127, 257, 65_535, usize::MAX] {
        let expected = initial + offset as u128 * u128::from(player.clock.increment());
        let pos = player.position_at(offset);
        assert_eq!(
            u128::from(pos.tick) * u128::from(threshold) + u128::from(pos.phase),
            expected
        );
    }
}
