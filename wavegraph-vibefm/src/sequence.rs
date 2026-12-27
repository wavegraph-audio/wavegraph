//! One sample clock for four independent clips. Edits latch on sixteenths,
//! shuffle on eighths, and new clips on the shared bar boundary.
//! Reassigned instruments join on the next shared sixteenth.

use crate::{
    edit::{EMPTY, Edit, Pattern, Voicing},
    instrument::Instrument,
};
use wavegraph_core::midi::MidiMessage;
use wavegraph_patterns::{Bank, Clip, SLOTS};
use wavegraph_sequencer::{Clock, Shuffle, TICKS_PER_BAR, TICKS_PER_STEP, Transport, clip::Cursor};

mod host;
pub(crate) mod page;
mod playback;
pub(crate) use page::PatternPage;

struct Lane {
    instrument: Instrument,
    joining: bool,
    patterns: [Pattern; SLOTS],
    lengths: [u8; SLOTS],
    slot: u8,
    requested: u8,
    cursor: Cursor<Edit>,
    notes: playback::Notes,
}

impl Lane {
    fn new(instrument: Instrument) -> Self {
        Self {
            instrument,
            joining: false,
            patterns: [[Edit::INHERIT; 64]; SLOTS],
            lengths: [0; SLOTS],
            slot: 0,
            requested: 0,
            cursor: Cursor::new(Edit::INHERIT),
            notes: playback::Notes::default(),
        }
    }

    fn restart(&mut self) {
        self.slot = self.requested;
        self.joining = false;
        self.cursor = Cursor::new(Edit::INHERIT);
        self.notes = playback::Notes::default();
    }
}

/// The straight clock divides each eighth into sixteen ticks. Shuffle moves
/// the interior ticks, leaving both ends fixed. Changing the ratio inside
/// a pair could cross an already played tick, so both sixteenths share
/// the value captured at the first onset.
#[derive(Default)]
struct Groove {
    requested: Shuffle,
    active: Shuffle,
    straight: u8,
    next: u8,
}

impl Groove {
    fn restart(&mut self) {
        // The restarted clock has a pending downbeat at the first sample.
        self.straight = 15;
    }

    fn wait(&self, clock: &Clock) -> Option<usize> {
        if self.active.amount() == 0 {
            return None;
        }
        self.active.frames_until(clock, self.straight, self.next)
    }

    fn take_tick(&mut self, clock: &mut Clock) -> bool {
        let edge = clock.take_tick();
        if edge {
            self.straight = self.straight.wrapping_add(1) % 16;
            if self.straight == 0 {
                self.active = self.requested;
                self.next = 1;
                return true;
            }
        }
        if self.active.amount() == 0 {
            return edge;
        }

        // Even at 300 BPM and the minimum 1 kHz sample rate, the short half
        // of a triplet spans 1000 * 60 / (300 * 32) * 2/3 > 4 frames per tick.
        // At most one shuffled tick can therefore fall on this frame.
        if self.wait(clock) == Some(0) {
            self.next = self.next.saturating_add(1);
            return true;
        }
        false
    }
}

pub(crate) struct Sequence {
    // Validate each factory slot once at startup. All four lanes may
    // borrow the same clip, but their cursors and edits are independent.
    clips: [[Clip<'static>; SLOTS]; 4],
    lanes: [Lane; 4],
    clock: Clock,
    rate: u32,
    host: Option<host::Timeline>,
    groove: Groove,
    transport: Transport,
    // Tick about to sound, including shuffled timing. Keep the full
    // count so a new three-step loop can join in phase across bar lines.
    next_tick: u32,
    visit: u32,
    restart: bool,
}

impl Sequence {
    pub(crate) fn new(rate: u32) -> Self {
        Self {
            clips: Bank::ACID_RACK
                .map(|bank| core::array::from_fn(|slot| bank.clip(slot).expect("factory slot"))),
            lanes: Instrument::DEFAULTS.map(Lane::new),
            clock: Clock::new(rate, 1),
            rate,
            host: None,
            groove: Groove::default(),
            transport: Transport::INITIAL,
            next_tick: 0,
            visit: 0,
            restart: false,
        }
    }

    pub(crate) fn transport(&mut self, transport: Transport) {
        if self.host.is_none() && !self.transport.same_run(transport) {
            self.restart = true;
            self.next_tick = 0;
            self.clock.restart();
            self.groove.restart();
        }
        self.clock.set_tempo(transport.bpm);
        self.transport = transport;
    }

    pub(crate) fn generation(&self) -> u32 {
        self.transport.generation
    }

    pub(crate) fn set_shuffle(&mut self, shuffle: Shuffle) {
        self.groove.requested = shuffle;
    }

    pub(crate) fn instrument(&self, channel: usize) -> Instrument {
        self.lanes[channel].instrument
    }

    /// The rack releases the former voice. Forget its gates and edits
    /// before the reader supplies the replacement's patterns. Even a
    /// round trip to the same model can represent a fresh assignment.
    pub(crate) fn assign(
        &mut self,
        channel: usize,
        instrument: Instrument,
        slot: u8,
    ) -> Option<Instrument> {
        if usize::from(slot) >= SLOTS {
            return None;
        }
        let playing = self.playing();
        let lane = self.lanes.get_mut(channel)?;
        let previous = core::mem::replace(&mut lane.instrument, instrument);
        lane.patterns.fill([Edit::INHERIT; 64]);
        lane.lengths.fill(0);
        lane.requested = slot;
        lane.restart();
        lane.joining = playing;
        Some(previous)
    }

    pub(crate) fn select(&mut self, channel: usize, slot: u8) {
        if let Some(lane) = self.lanes.get_mut(channel)
            && usize::from(slot) < SLOTS
        {
            lane.requested = slot;
        }
    }

    pub(crate) fn set_pattern(&mut self, channel: usize, slot: u8, pattern: &Pattern) {
        if let Some(dest) = self
            .lanes
            .get_mut(channel)
            .and_then(|lane| lane.patterns.get_mut(usize::from(slot)))
        {
            *dest = *pattern;
        }
    }

    /// Limit a single slot to its first `steps` sixteenths. Zero restores
    /// the source length. The shared bar clock keeps running independently.
    pub(crate) fn set_length(&mut self, channel: usize, slot: u8, steps: u8) {
        let index = usize::from(slot);
        if let Some(lane) = self.lanes.get_mut(channel)
            && let Some(clip) = self.clips[lane.instrument.model(channel)].get(index)
            && u16::from(steps) <= clip.length() / TICKS_PER_STEP
        {
            lane.lengths[index] = steps;
        }
    }

    /// Identify each audible sixteenth independently of the host position.
    /// A loop or seek can revisit the same step on a later recording pass.
    pub(crate) fn sounding_step(&self) -> u32 {
        self.visit
    }

    pub(crate) fn position(&self, channel: usize) -> Option<(u8, u8)> {
        let lane = self.lanes.get(channel)?;
        (self.playing() && !lane.joining).then(|| {
            (
                lane.slot,
                u8::try_from(lane.cursor.step()).expect("four-bar clip"),
            )
        })
    }

    #[cfg(test)]
    pub(crate) fn tick(&mut self, mut deliver: impl FnMut(usize, MidiMessage)) {
        self.tick_voiced(|ch, message, _| deliver(ch, message));
    }

    pub(crate) fn tick_voiced(&mut self, mut deliver: impl FnMut(usize, MidiMessage, Voicing)) {
        self.wrap_host_loop();
        let reset = core::mem::take(&mut self.restart);
        let playing_tick = if let Some(host) = self.host {
            let due = host.due(self.next_tick, self.groove.active);
            if due && self.next_tick.is_multiple_of(16) {
                self.groove.active = self.groove.requested;
            }
            due
        } else {
            self.transport.playing() && self.groove.take_tick(&mut self.clock)
        };
        if !reset && !playing_tick {
            return;
        }
        let downbeat = self.next_tick.is_multiple_of(u32::from(TICKS_PER_BAR));
        for (channel, lane) in self.lanes.iter_mut().enumerate() {
            if reset || (downbeat && lane.requested != lane.slot) {
                deliver(channel, MidiMessage::Control(123, 0), EMPTY);
                lane.restart();
                if reset && self.host.is_some() {
                    lane.joining = true;
                }
            }
            if playing_tick {
                let clip = self.clips[lane.instrument.model(channel)][usize::from(lane.slot)];
                lane.advance(channel, clip, self.next_tick, &mut deliver);
            }
        }
        if playing_tick {
            if self.next_tick.is_multiple_of(u32::from(TICKS_PER_STEP)) {
                self.visit = self.visit.wrapping_add(1);
            }
            self.next_tick = self.next_tick.wrapping_add(1);
        }
    }

    pub(crate) fn advance(&mut self, frames: usize) -> usize {
        if let Some(host) = &mut self.host {
            host.advance(self.next_tick, self.groove.active, frames)
        } else if self.transport.playing() {
            // Stop at the earlier of a straight tick and a fractional clip
            // tick, even when neither coincides with a host block boundary.
            let wait = self.groove.wait(&self.clock).unwrap_or(frames);
            self.clock.advance(frames.min(wait))
        } else {
            frames
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;
    use crate::edit::{BassEdit, drum_lane};
    use alloc::vec::Vec;
    use wavegraph_core::midi::Note;

    /// At 3200 Hz and 120 BPM, each 32-PPQN tick spans exactly 50 frames.
    fn running() -> (Sequence, Transport) {
        let mut seq = Sequence::new(3200);
        let mut transport = Transport::new(120);
        transport.toggle();
        seq.transport(transport);
        (seq, transport)
    }

    fn collect(seq: &mut Sequence, len: usize, block: usize) -> Vec<(usize, usize, MidiMessage)> {
        let mut result = Vec::new();
        let mut frame = 0_usize;
        while frame < len {
            let end = frame.saturating_add(block).min(len);
            while frame < end {
                seq.tick(|ch, msg| result.push((frame, ch, msg)));
                let count = seq.advance(end.saturating_sub(frame));
                assert_ne!(count, 0);
                frame = frame.saturating_add(count);
            }
        }
        result
    }

    #[test]
    fn arbitrary_buffers_keep_the_factory_performance_and_boundary_releases() {
        for slot in 0..SLOTS {
            let slot = u8::try_from(slot).expect("factory slot");
            check_factory_slot(slot);
        }
    }

    fn check_factory_slot(slot: u8) {
        let (mut seq, _) = running();
        let (mut other, _) = running();
        for channel in 0..4 {
            seq.select(channel, slot);
            other.select(channel, slot);
        }
        let events = collect(&mut seq, 25_601, 117);
        assert_eq!(events, collect(&mut other, 25_601, 256));
        for (channel, bank) in Bank::ACID_RACK.into_iter().enumerate() {
            let clip = bank.clip(usize::from(slot)).expect("factory bank");
            let original: Vec<_> = clip
                .events
                .iter()
                .map(|e| (usize::from(e.tick()).saturating_mul(50), e.message()))
                .collect();
            let got: Vec<_> = events
                .iter()
                .filter(|(_, ch, _)| *ch == channel)
                .map(|(t, _, e)| (*t, *e))
                .collect();
            assert_eq!(got[0], (0, MidiMessage::Control(123, 0)));
            assert_eq!(got.get(1..=original.len()), Some(original.as_slice()));
        }
    }

    #[test]
    fn each_assigned_model_keeps_its_factory_events_on_the_destination_strip() {
        let (mut base, _) = running();
        let expected = collect(&mut base, 25_601, 79);
        let strip = |events: &[(usize, usize, MidiMessage)], channel| {
            events
                .iter()
                .filter_map(|&(frame, ch, m)| (ch == channel).then_some((frame, m)))
                .collect::<Vec<_>>()
        };
        for instrument in Instrument::ALL {
            let (mut seq, _) = running();
            for (ch, former) in Instrument::DEFAULTS.into_iter().enumerate() {
                assert_eq!(seq.assign(ch, instrument, 0), Some(former));
            }
            let events = collect(&mut seq, 25_601, 117);
            for ch in 0..4 {
                assert_eq!(seq.instrument(ch), instrument);
                assert_eq!(strip(&events, ch), strip(&expected, instrument.model(ch)));
            }
        }
    }

    #[test]
    fn changing_a_sounding_bass_to_an_odd_length_kit_joins_on_the_next_step() {
        let (mut seq, _) = running();
        let (mut reference, _) = running();
        let bass = Edit::SILENT_BASS.with_bass(BassEdit::Play {
            note: Note {
                number: 52,
                velocity: 81,
            },
            gate: 6,
            slide: false,
        });
        seq.set_pattern(0, 0, &[bass; 64]);
        let _ = collect(&mut seq, 6601, 251);
        let _ = collect(&mut reference, 6601, 73);

        // Halfway into step 16 (zero-based), a rejected assignment leaves
        // the bass running. A valid one discards its pending gate release.
        assert_eq!(seq.assign(0, Instrument::Tr909, 16), None);
        assert_eq!(seq.position(0), Some((0, 16)));
        assert_eq!(seq.assign(0, Instrument::Tr909, 2), Some(Instrument::Tb303));
        assert_eq!(seq.position(0), None);
        let mut kit = [Edit::SILENT_KIT; 64];
        kit[2] = kit[2].with_drum(5, Some(92));
        seq.set_pattern(0, 2, &kit);
        seq.set_length(0, 2, 3);

        // The next sixteenth is at frame 6800. Its global index 17
        // wraps to index 2 of the three-step phrase, not index 1 of the bar.
        let mut events = collect(&mut seq, 1200, 59);
        let number = crate::link::drum_note(3, 5);
        let hits: Vec<_> = events
            .iter()
            .copied()
            .filter(|&(_, ch, _)| ch == 0)
            .collect();
        assert_eq!(
            hits,
            [
                (
                    199,
                    0,
                    MidiMessage::On(Note {
                        number,
                        velocity: 92
                    })
                ),
                (299, 0, MidiMessage::Off(number)),
            ]
        );
        events.retain(|&(_, ch, _)| ch != 0);
        let mut expected = collect(&mut reference, 1200, 128);
        expected.retain(|&(_, ch, _)| ch != 0);
        assert_eq!(events, expected);
    }

    #[test]
    fn a_coalesced_round_trip_rejoins_at_the_shuffled_boundary() {
        let (mut seq, _) = running();
        let note = Note {
            number: 45,
            velocity: 106,
        };
        let cell = Edit::SILENT_BASS.with_bass(BassEdit::Play {
            note,
            gate: 6,
            slide: false,
        });
        seq.set_pattern(0, 0, &[cell; 64]);
        seq.set_shuffle(Shuffle::new(100).expect("triplet swing"));
        let _ = collect(&mut seq, 101, 31);

        // The audio thread saw a 303 both before and after the change.
        // Its old release at frame 400 must not reach the new voice.
        assert_eq!(seq.assign(0, Instrument::Tb303, 0), Some(Instrument::Tb303));
        seq.set_pattern(0, 0, &[cell; 64]);
        let gap = collect(&mut seq, 433, 128);
        assert!(!gap.iter().any(|&(_, ch, _)| ch == 0));
        assert_eq!(seq.position(0), None);

        // The second step starts 2/3 of the way into the 800-frame pair.
        let first = collect(&mut seq, 1, 1);
        assert!(first.contains(&(0, 0, MidiMessage::On(note))));
        assert_eq!(seq.position(0), Some((0, 1)));
    }

    #[test]
    fn shuffle_moves_both_gates_and_hits_and_changes_only_on_eighths() {
        let perform = |block| {
            let (mut seq, _) = running();
            let pulse = Edit::SILENT_KIT.with_drum(0, Some(95));
            seq.set_pattern(2, 0, &[pulse; 64]);
            seq.set_shuffle(Shuffle::new(100).expect("full shuffle"));
            let mut events = collect(&mut seq, 123, block);
            seq.set_shuffle(Shuffle::default());
            events.extend(
                collect(&mut seq, 1_478, block)
                    .into_iter()
                    .map(|(at, ch, m)| (at.saturating_add(123), ch, m)),
            );
            events
        };
        let events = perform(251);
        assert_eq!(events, perform(1));
        let drum: Vec<_> = events
            .iter()
            .filter_map(|&(frame, ch, event)| {
                (ch == 2 && !matches!(event, MidiMessage::Control(..))).then_some(frame)
            })
            .collect();
        // One eighth lasts 800 frames. The first long step is 2/3 of
        // that, rounded up to frame 534. Its two-tick gate lasts 1/4
        // of that step. The second pair is straight again.
        assert_eq!(drum, [0, 134, 534, 600, 800, 900, 1200, 1300, 1600]);
    }

    #[test]
    fn editing_velocity_keeps_the_original_drum_order_and_gates() {
        let (mut base, _) = running();
        let (mut edited, _) = running();
        let mut expected = collect(&mut base, 25_600, 117);
        for channel in [2, 3] {
            let mut pattern = [Edit::INHERIT; 64];
            for (frame, ch, msg) in &mut expected {
                if *ch == channel
                    && let MidiMessage::On(note) = msg
                {
                    let voice = drum_lane(channel, note.number).expect("known drum voice");
                    let index = *frame / 400;
                    note.velocity = 54;
                    pattern[index] = pattern[index].with_drum(voice, Some(note.velocity));
                }
            }
            edited.set_pattern(channel, 0, &pattern);
        }
        assert_eq!(collect(&mut edited, 25_600, 256), expected);
    }

    #[test]
    fn replacing_one_drum_row_does_not_move_or_erase_the_other_voices() {
        for channel in [2, 3] {
            let (mut base, _) = running();
            let (mut edited, _) = running();
            let mut row = [Edit::INHERIT.with_drum(0, Some(0)); 64];
            row[1] = row[1].with_drum(0, Some(85));
            edited.set_pattern(channel, 0, &row);

            let mut kicks = Vec::new();
            let untouched = |(_, ch, msg): &(usize, usize, MidiMessage)| {
                let number = match msg {
                    MidiMessage::On(note) => note.number,
                    MidiMessage::Off(number) => *number,
                    MidiMessage::Control(..) => return true,
                };
                *ch != channel || drum_lane(*ch, number) != Some(0)
            };
            let mut got = collect(&mut edited, 6400, 67);
            got.retain(|event| {
                if untouched(event) {
                    return true;
                }
                kicks.push((event.0, event.2));
                false
            });
            let expected: Vec<_> = collect(&mut base, 6400, 128)
                .into_iter()
                .filter(untouched)
                .collect();
            assert_eq!(got, expected);
            let number = crate::link::drum_note(channel, 0);
            assert_eq!(
                kicks,
                [
                    (
                        400,
                        MidiMessage::On(Note {
                            number,
                            velocity: 85
                        })
                    ),
                    (500, MidiMessage::Off(number)),
                ]
            );
        }
    }

    #[test]
    fn replacing_a_running_pattern_finishes_the_latched_gate_and_drops_automation() {
        let (mut seq, _) = running();
        let mut pattern = [Edit::SILENT_BASS; 64];
        let note = Note {
            number: 51,
            velocity: 123,
        };
        pattern[0] = Edit::SILENT_BASS.with_bass(BassEdit::Play {
            note,
            gate: 3,
            slide: false,
        });
        seq.set_pattern(0, 0, &pattern);
        let first = collect(&mut seq, 1, 1);
        assert!(first.contains(&(0, 0, MidiMessage::On(note))));
        assert!(first.contains(&(0, 0, MidiMessage::Control(121, 0))));
        assert!(
            !first
                .iter()
                .any(|(_, ch, msg)| *ch == 0 && matches!(msg, MidiMessage::Control(74, _)))
        );
        seq.set_pattern(0, 0, &[Edit::SILENT_BASS; 64]);
        let rest: Vec<_> = collect(&mut seq, 25_600, 127)
            .into_iter()
            .filter(|&(_, ch, _)| ch == 0)
            .collect();
        assert_eq!(rest, [(149, 0, MidiMessage::Off(note.number))]);
    }

    #[test]
    fn a_loop_boundary_keeps_the_captured_slide_until_the_new_first_step() {
        check_slide_boundary(3);
        check_slide_boundary(64);
    }

    fn check_slide_boundary(steps: u8) {
        let (mut seq, _) = running();
        seq.set_length(0, 0, steps);
        let tail = usize::from(steps).checked_sub(1).expect("nonempty loop");
        let boundary = usize::from(steps).saturating_mul(400);
        let mut pattern = [Edit::SILENT_BASS; 64];
        let last = Note {
            number: 52,
            velocity: 88,
        };
        let first = Note {
            number: 61,
            velocity: 115,
        };
        pattern[tail] = Edit::SILENT_BASS.with_bass(BassEdit::Play {
            note: last,
            gate: 1,
            slide: true,
        });
        seq.set_pattern(0, 0, &pattern);
        let events = collect(&mut seq, boundary.saturating_sub(1), 257);
        assert!(events.contains(&(tail.saturating_mul(400), 0, MidiMessage::On(last))));
        assert!(
            !events
                .iter()
                .any(|&(_, ch, msg)| ch == 0 && msg == MidiMessage::Off(last.number))
        );

        // The outgoing slide is already latched, but we can still change
        // the destination until the very last sample before the loop.
        pattern[tail] = Edit::SILENT_BASS;
        pattern[0] = Edit::SILENT_BASS.with_bass(BassEdit::Play {
            note: first,
            gate: 1,
            slide: false,
        });
        seq.set_pattern(0, 0, &pattern);
        let seam: Vec<_> = collect(&mut seq, 52, 51)
            .into_iter()
            .filter(|&(_, ch, _)| ch == 0)
            .collect();
        assert_eq!(
            seam,
            [
                (1, 0, MidiMessage::On(first)),
                (1, 0, MidiMessage::Off(last.number)),
                (51, 0, MidiMessage::Off(first.number)),
            ]
        );
    }

    #[test]
    fn three_and_five_step_loops_launch_new_slots_on_the_same_bar() {
        let (mut seq, _) = running();
        let mut pattern = [Edit::SILENT_KIT; 64];
        pattern[0] = Edit::SILENT_KIT.with_drum(0, Some(96));
        for (ch, steps, next) in [(2, 3, 2), (3, 5, 7)] {
            seq.set_pattern(ch, 0, &pattern);
            seq.set_length(ch, 0, steps);
            seq.set_length(ch, 1, next);
        }
        let _ = collect(&mut seq, 1, 1);
        seq.select(2, 1);
        seq.select(3, 1);
        let bar = collect(&mut seq, 6399, 117);
        let attacks = |channel| {
            bar.iter()
                .filter_map(|&(frame, ch, msg)| {
                    (ch == channel && matches!(msg, MidiMessage::On(_)))
                        .then_some(frame.saturating_add(1))
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(attacks(2), [1200, 2400, 3600, 4800, 6000]);
        assert_eq!(attacks(3), [2000, 4000, 6000]);
        for ch in [2, 3] {
            assert_eq!(seq.position(ch), Some((0, 0)));
        }
        let boundary = collect(&mut seq, 1, 1);
        for ch in [2, 3] {
            assert!(boundary.contains(&(0, ch, MidiMessage::Control(123, 0))));
            assert_eq!(seq.position(ch), Some((1, 0)));
        }
        let _ = collect(&mut seq, 800, 251);
        assert_eq!(seq.position(2), Some((1, 0)));
        assert_eq!(seq.position(3), Some((1, 2)));
    }

    #[test]
    fn shortening_behind_the_cursor_finishes_the_current_sixteenth() {
        let (mut seq, _) = running();
        let note = Note {
            number: 62,
            velocity: 95,
        };
        let mut pattern = [Edit::SILENT_BASS; 64];
        pattern[3] = Edit::SILENT_BASS.with_bass(BassEdit::Play {
            note,
            gate: 6,
            slide: false,
        });
        seq.set_pattern(0, 0, &pattern);
        let _ = collect(&mut seq, 1210, 113);
        seq.set_length(0, 0, 2);
        let tail = collect(&mut seq, 390, 128);
        assert!(tail.contains(&(290, 0, MidiMessage::Off(note.number))));
        assert_eq!(seq.position(0), Some((0, 3)));
        let _ = collect(&mut seq, 1, 1);
        assert_eq!(seq.position(0), Some((0, 0)));
        seq.set_length(0, 0, 0);
        let _ = collect(&mut seq, 800, 257);
        assert_eq!(seq.position(0), Some((0, 2)));
    }

    #[test]
    fn step_gates_latch_and_pending_patterns_start_together_at_the_next_bar() {
        let (mut seq, mut transport) = running();
        let mut pattern = [Edit::INHERIT; 64];
        pattern[0] = Edit::INHERIT.with_bass(BassEdit::Rest);
        seq.set_pattern(0, 0, &pattern);
        let first = collect(&mut seq, 1, 1);
        assert!(
            !first
                .iter()
                .any(|(_, ch, msg)| *ch == 0 && matches!(msg, MidiMessage::On(_)))
        );
        assert!(
            first
                .iter()
                .any(|(_, ch, msg)| *ch == 0 && matches!(msg, MidiMessage::Control(74, _)))
        );
        assert!(
            first
                .iter()
                .any(|(_, ch, msg)| *ch == 3 && matches!(msg, MidiMessage::On(_)))
        );
        seq.select(0, 1);
        seq.select(3, 3);
        assert_eq!(seq.position(0), Some((0, 0)));
        let before = collect(&mut seq, 6399, 71);
        assert!(
            !before
                .iter()
                .any(|(_, _, msg)| *msg == MidiMessage::Control(123, 0))
        );
        let boundary = collect(&mut seq, 1, 1);
        let switched: Vec<_> = boundary
            .iter()
            .filter(|(_, _, msg)| *msg == MidiMessage::Control(123, 0))
            .map(|(_, ch, _)| *ch)
            .collect();
        assert_eq!(switched, [0, 3]);
        assert_eq!(seq.position(0), Some((1, 0)));
        assert_eq!(seq.position(1), Some((0, 16)));
        transport.toggle();
        seq.transport(transport);
        assert_eq!(collect(&mut seq, 512, 64).len(), 4);
        assert_eq!(seq.position(0), None);
    }
}
