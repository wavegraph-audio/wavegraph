//! Phase-lock the four lanes to the first sample of each host block.
//! The SDK supplies a quarter-note timeline for Link, DAWs, and MIDI clock.
//! The native clock stays independent when no timeline is available.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Finite host positions, positive sample rates, and bounded tick distances"
)]

use super::{Sequence, Shuffle};
use vibefm::Transport;
use wavegraph_sequencer::TICKS_PER_BEAT;

// The products and sums at block boundaries round in proportion to
// absolute beat position. Allow sixteen units of relative precision, with
// a small floor near zero. A fixed microtick tolerance can fire a frame
// early at 384 kHz. Cap the allowance for very long-running sessions.
fn tolerance(tick: f64) -> f64 {
    (16.0 * f64::EPSILON * tick.abs()).clamp(1e-12, 1e-6)
}

#[derive(Clone, Copy)]
pub(super) struct Timeline {
    now: f64,
    per_frame: f64,
    cycle: Option<(f64, f64)>,
}

impl Timeline {
    fn new(position: Transport, rate: u32) -> Option<Self> {
        if !position.playing {
            return Some(Self {
                now: 0.0,
                per_frame: 0.0,
                cycle: None,
            });
        }
        let scale = f64::from(TICKS_PER_BEAT);
        let now = position.beat * scale;
        // Leave a full block and one eighth of headroom in the u32
        // cursor. A negative count-in waits for beat zero.
        let range = -1_000_000.0..f64::from(u32::MAX - 1024);
        if !range.contains(&now) || !(20.0..=999.0).contains(&position.bpm) || rate < 1000 {
            return None;
        }
        // Quarter notes/minute * ticks/quarter / (seconds/minute * Hz).
        let per_frame = f64::from(position.bpm) * scale / (60.0 * f64::from(rate));
        let cycle = position.loop_range.and_then(|(a, b)| {
            let (start, end) = (a * scale, b * scale);
            // Disregard malformed loops and preroll past a stale endpoint.
            (range.contains(&start) && range.contains(&end) && end - start >= 1.0 && now < end)
                .then_some((start, end))
        });
        Some(Self {
            now,
            per_frame,
            cycle,
        })
    }

    fn playing(self) -> bool {
        self.per_frame > 0.0
    }

    // Match Shuffle::frames_until in fractional ticks. Within an eighth
    // the offbeat moves from tick 8 to 16 * 2/3, a delay of 8/3 at 100%.
    // Both slopes are linear and the two ends remain fixed.
    fn target(tick: u32, shuffle: Shuffle) -> f64 {
        let k = tick % 16;
        f64::from(tick) + f64::from(k.min(16 - k)) * f64::from(shuffle.amount()) / 300.0
    }

    pub(super) fn due(self, tick: u32, shuffle: Shuffle) -> bool {
        self.playing() && self.now + tolerance(self.now) >= Self::target(tick, shuffle)
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Timeline::new bounds absolute ticks, and preroll starts at zero"
    )]
    fn first_step(shuffle: Shuffle, from: f64) -> u32 {
        // Start at the enclosing eighth. At most two sixteenths precede
        // the new position. Never replay notes skipped by a seek.
        let mut tick = (from.max(0.0) as u32 / 16) * 16;
        for _ in 0..2 {
            if Self::target(tick, shuffle) + tolerance(from) >= from {
                break;
            }
            tick += 8;
        }
        tick
    }

    pub(super) fn advance(&mut self, tick: u32, shuffle: Shuffle, frames: usize) -> usize {
        if !self.playing() || frames == 0 {
            return frames;
        }
        let mut target = Self::target(tick, shuffle);
        if let Some((_, end)) = self.cycle {
            target = target.min(end);
        }
        // The rack has consumed all edges at this sample. Find the first
        // frame reaching the next edge, bounded by the current render span.
        // Binary search keeps the float-to-index conversion out of no_std.
        let at = |n| {
            let frames = u32::try_from(n).expect("audio span");
            self.now + self.per_frame * f64::from(frames)
        };
        let limit = target - tolerance(target);
        let (mut lo, mut hi) = (1, frames);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if at(mid) >= limit {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        self.now = at(lo);
        lo
    }
}

impl Sequence {
    pub(super) fn playing(&self) -> bool {
        self.host
            .map_or_else(|| self.transport.playing(), Timeline::playing)
    }

    /// Snap to the observed phase every block. Preserve the cursor on
    /// continuous blocks, even if a tempo change altered the new slope.
    pub(crate) fn follow(&mut self, position: Option<Transport>) {
        // An endpoint can fall exactly between two callbacks. Resolve it
        // before comparing the host's new phase with our predicted end.
        self.wrap_host_loop();
        let next = position.and_then(|p| Timeline::new(p, self.rate));
        let previous = core::mem::replace(&mut self.host, next);
        let Some(host) = next else {
            if previous.is_some() {
                self.clock.restart();
                self.groove.restart();
                self.next_tick = 0;
                self.restart = true;
            }
            return;
        };
        let continuous = previous.is_some_and(|old| {
            // A host can round the block boundary to an adjacent sample.
            old.playing() == host.playing()
                && (old.now - host.now).abs() <= 2.0 * old.per_frame + tolerance(host.now)
        });
        if !continuous {
            self.groove.active = self.groove.requested;
            self.next_tick = Timeline::first_step(self.groove.active, host.now);
            self.restart = true;
        }
    }

    pub(super) fn wrap_host_loop(&mut self) {
        let Some(host) = &mut self.host else {
            return;
        };
        if let Some((start, end)) = host.cycle
            && host.now + tolerance(end) >= end
        {
            // Carry any sub-sample overshoot into the new pass. The first
            // eligible step is determined by the exact loop point.
            host.now = start + (host.now - end).max(0.0);
            self.groove.active = self.groove.requested;
            self.next_tick = Timeline::first_step(self.groove.active, start);
            self.restart = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(beat: f64, bpm: f32) -> Transport {
        Transport {
            playing: true,
            beat,
            bpm,
            ..Transport::default()
        }
    }

    #[test]
    fn fractional_bpm_keeps_the_same_edges_across_block_sizes() {
        for size in [1, 17, 127, 256] {
            let mut seq = Sequence::new(3200);
            let mut now = 0_u32;
            let mut observed = 0;
            while now < 800 {
                // 120.5 BPM at 3200 Hz gives 241/12000 ticks per frame.
                let beat = f64::from(now) * 241.0 / (12000.0 * 32.0);
                seq.follow(Some(position(beat, 120.5)));
                let end = (now + size).min(800);
                while now < end {
                    let tick = seq.next_tick;
                    seq.tick(|_, _| {});
                    if seq.next_tick != tick {
                        assert_eq!(tick, observed);
                        assert_eq!(now, (tick * 12000).div_ceil(241));
                        observed += 1;
                    }
                    let n = seq.advance(usize::try_from(end - now).expect("span"));
                    assert!(n > 0);
                    now += u32::try_from(n).expect("span");
                }
            }
            assert_eq!(observed, 17);
        }
    }

    #[test]
    fn a_near_boundary_cannot_advance_the_attack_by_one_frame() {
        // Tick 135 at 120.5 BPM lands at frame 806639 + 1/241.
        let beat = 806639.0 * 120.5 / (60.0 * 384000.0);
        let mut host = Timeline::new(position(beat, 120.5), 384000).expect("timeline");
        assert!(!host.due(135, Shuffle::default()));
        assert_eq!(host.advance(135, Shuffle::default(), 16), 1);
        assert!(host.due(135, Shuffle::default()));
    }

    #[test]
    fn seek_joins_an_odd_loop_and_stop_holds_even_without_tempo() {
        let mut seq = Sequence::new(3200);
        seq.set_length(0, 0, 3);
        seq.follow(Some(position(1.125, 120.0)));
        seq.tick(|_, _| {});
        assert_eq!(seq.position(0), None);
        assert_eq!(seq.advance(256), 200);
        seq.tick(|_, _| {});
        // Sixteenth 5 is step 2 of a three-step phrase.
        assert_eq!(seq.position(0), Some((0, 2)));
        seq.follow(Some(Transport::default()));
        seq.tick(|_, _| {});
        assert_eq!(seq.position(0), None);
        assert_eq!(seq.advance(256), 256);
        seq.follow(None);
        assert!(!seq.playing());
    }

    #[test]
    fn a_loop_inside_or_between_blocks_keeps_the_first_attack() {
        for split in [false, true] {
            let mut seq = Sequence::new(3200);
            let mut host = position(0.49, 120.0);
            host.loop_range = Some((0.0, 0.5001));
            seq.follow(Some(host));
            seq.tick(|_, _| {});
            assert_eq!(seq.advance(256), 16);
            seq.tick(|_, _| {});
            assert_eq!(seq.advance(256), 1);
            if split {
                host.beat = 0.49 + 17.0 / 1600.0 - 0.5001;
                seq.follow(Some(host));
            }
            seq.tick(|_, _| {});
            assert_eq!(seq.next_tick, 1);
            assert_eq!(seq.position(0), Some((0, 0)));
            assert_eq!(seq.advance(256), 50);
        }
    }

    #[test]
    fn each_loop_pass_starts_a_new_recording_visit() {
        let mut seq = Sequence::new(3200);
        let mut host = position(0.0, 120.0);
        host.loop_range = Some((0.0, 0.25));
        seq.follow(Some(host));
        seq.tick(|_, _| {});
        let first = seq.sounding_step();
        assert_eq!(seq.position(0), Some((0, 0)));
        // At 3200 Hz and 120 BPM a sixteenth spans eight 50-frame ticks.
        for _ in 0..8 {
            assert_eq!(seq.sounding_step(), first);
            assert_eq!(seq.advance(64), 50);
            seq.tick(|_, _| {});
        }
        assert_eq!(seq.position(0), Some((0, 0)));
        assert_ne!(seq.sounding_step(), first);
    }

    #[test]
    fn shuffle_moves_the_offbeat_and_clock_loss_restarts_local_time() {
        let mut seq = Sequence::new(3200);
        let mut local = wavegraph_sequencer::Transport::new(120);
        local.toggle();
        seq.transport(local);
        seq.set_shuffle(Shuffle::new(100).expect("triplet"));
        seq.follow(Some(position(0.25, 120.0)));
        seq.tick(|_, _| {});
        // At 120 BPM a quarter lasts 1600 frames. From its straight
        // sixteenth to its swung one is (1/3 - 1/4) * 1600 frames.
        assert_eq!(seq.advance(256), 134);
        seq.tick(|_, _| {});
        assert_eq!(seq.next_tick, 9);
        seq.follow(None);
        seq.tick(|_, _| {});
        assert_eq!(seq.next_tick, 1);
        seq.follow(None);
        seq.tick(|_, _| {});
        assert_eq!(seq.next_tick, 1);
    }
}
