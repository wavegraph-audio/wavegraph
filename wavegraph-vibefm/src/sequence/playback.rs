//! Merge a latched sixteenth with its underlying MIDI events. The shared
//! cursor delivers original messages in order, then asks for any new notes.
//! Only the bass lines need to hand an open gate across a step boundary.

use super::{Clip, Edit, Lane, MidiMessage, Pattern, TICKS_PER_STEP};
use crate::{
    edit::{BassEdit, drum_lane},
    link::drum_note,
};
use core::convert::Infallible;
use wavegraph_303::tb03::SLIDE_CC;
use wavegraph_core::midi::Note;
use wavegraph_sequencer::clip::{self, Playback, Position, Source, Suppressed};

struct Steps<'a> {
    clip: Clip<'a>,
    pattern: &'a Pattern,
}

impl Source for Steps<'_> {
    type Edit = Edit;

    fn event(&self, index: usize) -> Option<clip::Event> {
        let event = self.clip.events.get(index)?;
        Some(clip::Event {
            tick: event.tick(),
            message: event.message(),
        })
    }

    fn edit(&self, step: u16) -> Edit {
        self.pattern[usize::from(step)]
    }
}

#[derive(Default)]
pub(super) struct Notes {
    suppressed: Suppressed,
    held: Option<u8>,
    slide_cc: u8,
    original_drums: u8,
}

impl Lane {
    pub(super) fn advance(&mut self, channel: usize, deliver: &mut impl FnMut(usize, MidiMessage)) {
        let slot = usize::from(self.slot);
        let steps = Steps {
            clip: self.clips[slot],
            pattern: &self.patterns[slot],
        };
        let mut gate = Gate {
            notes: &mut self.notes,
            deliver,
            channel,
            edited_edge: false,
            slide_from: None,
        };

        // Wait for a step boundary even when the new ending is already
        // behind the playhead. A cut skips the next factory attack. At the
        // natural end the source still owns its terminal releases.
        let tick = self.cursor.tick();
        let length = u16::from(self.lengths[slot]);
        if length != 0
            && length < steps.clip.length() / TICKS_PER_STEP
            && tick.is_multiple_of(TICKS_PER_STEP)
            && tick / TICKS_PER_STEP >= length
        {
            gate.cut(*self.cursor.edit());
            self.cursor.rewind();
        } else if tick == steps.clip.length() {
            let Ok(()) = self.cursor.read(&steps, &mut gate);
            self.cursor.rewind();
        }
        let Ok(()) = self.cursor.advance(&steps, &mut gate);
    }
}

struct Gate<'a, F> {
    notes: &'a mut Notes,
    deliver: &'a mut F,
    channel: usize,
    edited_edge: bool,
    slide_from: Option<u8>,
}

impl<F: FnMut(usize, MidiMessage)> Gate<'_, F> {
    fn send(&mut self, message: MidiMessage) {
        (self.deliver)(self.channel, message);
    }

    fn cut(&mut self, outgoing: Edit) {
        // Releases in the omitted tail will never arrive. Forget their
        // suppression bits before a new note can reuse the same pitch.
        self.notes.suppressed = Suppressed::EMPTY;
        if self.channel >= 2 {
            return;
        }
        // A factory overlap was written for a destination we just skipped.
        // Edited slides explicitly target the next step, including step one.
        // Leave their gate for begin_step to transfer after rewind.
        if outgoing.bass() == BassEdit::Inherit
            && let Some(old) = self.notes.held
        {
            self.bass(MidiMessage::Off(old));
        }
        if self.notes.slide_cc != 0 {
            self.bass(MidiMessage::Control(SLIDE_CC, 0));
        }
    }

    fn bass(&mut self, message: MidiMessage) {
        match message {
            MidiMessage::On(note) => {
                // The factory clip may have a glide programmed into this
                // attack even after we shortened the preceding gate. Mask
                // CC102 just for the retrigger and chase its original value.
                let retrigger =
                    self.edited_edge && self.slide_from.is_none() && self.notes.slide_cc >= 64;
                if retrigger {
                    self.send(MidiMessage::Control(SLIDE_CC, 0));
                }
                self.send(message);
                if retrigger {
                    self.send(MidiMessage::Control(SLIDE_CC, self.notes.slide_cc));
                }

                // Strike first so the 303 and MIDI output see a legato
                // change. A repeated pitch can change its accent but its
                // old release would also close the incoming note.
                self.notes.held = Some(note.number);
                if let Some(old) = self.slide_from.take().filter(|&p| p != note.number) {
                    self.send(MidiMessage::Off(old));
                }
                return;
            }
            MidiMessage::Off(pitch) if self.notes.held == Some(pitch) => self.notes.held = None,
            MidiMessage::Control(SLIDE_CC, value) => self.notes.slide_cc = value,
            _ => {}
        }
        self.send(message);
    }

    fn original_drum(&mut self, edit: Edit, mut message: MidiMessage) {
        // Keep velocity changes in the source position. Even simultaneous
        // hits can affect one another, e.g. an open and a closed hi-hat.
        if let MidiMessage::On(ref mut note) = message
            && let Some(voice) = drum_lane(self.channel, note.number)
            && let Some(velocity) = edit.drum(voice)
        {
            if velocity == 0 {
                self.notes.suppressed.cut(note.number);
                return;
            }
            self.notes.original_drums |= 1 << voice;
            note.velocity = velocity;
        }
        if self.notes.suppressed.permits(message, false, false) {
            self.send(message);
        }
    }

    fn inserted_drums(&mut self, phase: u16, edit: Edit) {
        // A new strike has the same two-tick gate as the factory kits.
        // Only empty source cells need this extra pair of messages.
        if edit == Edit::INHERIT || !matches!(phase, 0 | 2) {
            return;
        }
        for voice in 0..6 {
            if self.notes.original_drums & (1 << voice) == 0
                && let Some(velocity @ 1..=127) = edit.drum(voice)
            {
                let number = drum_note(self.channel, voice);
                self.send(if phase == 0 {
                    MidiMessage::On(Note { number, velocity })
                } else {
                    MidiMessage::Off(number)
                });
            }
        }
    }
}

impl<F: FnMut(usize, MidiMessage)> Playback<Edit> for Gate<'_, F> {
    type Error = Infallible;

    fn begin_step(&mut self, _: Position, previous: &Edit, next: &Edit) -> Result<(), Infallible> {
        if self.channel >= 2 {
            self.notes.original_drums = 0;
            return Ok(());
        }
        if next.blank() && !previous.blank() {
            // Release clip automation without cutting a live key.
            self.notes.slide_cc = 0;
            self.send(MidiMessage::Control(121, 0));
        }
        let outgoing = previous.bass();
        let incoming = next.bass();
        self.edited_edge = outgoing != BassEdit::Inherit || incoming != BassEdit::Inherit;
        if self.edited_edge
            && let Some(old) = self.notes.held.take()
        {
            // A factory slide holds for nine ticks. Once we assume
            // ownership at tick eight, its pending off must never reach a
            // replacement of the same pitch one tick later.
            if outgoing == BassEdit::Inherit {
                self.notes.suppressed.cut(old);
            }
            if incoming == BassEdit::Rest || matches!(outgoing, BassEdit::Play { slide: false, .. })
            {
                self.send(MidiMessage::Off(old));
            } else {
                self.slide_from = Some(old);
            }
        }
        Ok(())
    }

    fn original(
        &mut self,
        _: Position,
        edit: &Edit,
        message: MidiMessage,
    ) -> Result<(), Infallible> {
        if self.channel >= 2 {
            self.original_drum(*edit, message);
        } else if !edit.blank() || !matches!(message, MidiMessage::Control(..)) {
            let replace = edit.bass() != BassEdit::Inherit;
            let protect =
                replace && matches!(message, MidiMessage::Off(p) if self.notes.held == Some(p));
            if self.notes.suppressed.permits(message, replace, protect) {
                self.bass(message);
            }
        }
        Ok(())
    }

    fn edited(&mut self, at: Position, edit: &Edit) -> Result<(), Infallible> {
        if self.channel >= 2 {
            self.inserted_drums(at.phase, *edit);
            return Ok(());
        }
        if let BassEdit::Play { note, gate, slide } = edit.bass() {
            if at.phase == 0 {
                self.bass(MidiMessage::On(note));
            } else if !slide && at.phase == u16::from(gate) {
                self.bass(MidiMessage::Off(note.number));
            }
        }

        // No note arrived on the next step. A slide into an inherited
        // rest still ends at the step boundary.
        if let Some(old) = self.slide_from.take() {
            self.send(MidiMessage::Off(old));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;
    use crate::{
        output::{BASS_TRACKS, DISCONNECTED, Port},
        rack::Rack,
    };
    use alloc::vec::Vec;
    use wavegraph_patterns::{Bank, Event};
    use wavegraph_sequencer::Transport;

    const FROM: Note = Note {
        number: 48,
        velocity: 80,
    };
    const TO: Note = Note {
        number: 57,
        velocity: 112,
    };
    // Reproduce the overlap used by the factory 303 clips: the first
    // release follows the second attack by one tick.
    const SLIDE: [Event; 6] = [
        Event::new(0, MidiMessage::On(FROM)).expect("valid MIDI"),
        Event::new(8, MidiMessage::Control(SLIDE_CC, 127)).expect("valid MIDI"),
        Event::new(8, MidiMessage::On(TO)).expect("valid MIDI"),
        Event::new(9, MidiMessage::Off(FROM.number)).expect("valid MIDI"),
        Event::new(9, MidiMessage::Control(SLIDE_CC, 0)).expect("valid MIDI"),
        Event::new(14, MidiMessage::Off(TO.number)).expect("valid MIDI"),
    ];
    const SOURCE: Clip<'static> = Clip {
        bars: 1,
        pitches: &[],
        events: &SLIDE,
    };

    #[derive(Default)]
    struct Wire(Vec<(usize, [u8; 3])>);

    impl Port for Wire {
        fn midi(&mut self, frame: usize, bytes: [u8; 3]) -> bool {
            self.0.push((frame, bytes));
            true
        }
        fn pitch(&mut self, _: f32) {}
        fn gate(&mut self, _: bool) {}
    }

    fn routed(source: BassEdit, destination: BassEdit) -> Vec<(usize, [u8; 3])> {
        let mut rack = Rack::with_port(3200., Wire::default());
        let mut route = DISCONNECTED;
        route.bind(Some(BASS_TRACKS[0]));
        rack.attach(route);
        rack.sequence.lanes[0].clips[0] = SOURCE;
        let mut edits = [Edit::INHERIT; 64];
        edits[0] = Edit::INHERIT.with_bass(source);
        edits[1] = Edit::INHERIT.with_bass(destination);
        rack.sequence.set_pattern(0, 0, &edits);

        // 3200 Hz at 120 BPM puts each tick exactly 50 frames apart.
        let mut transport = Transport::new(120);
        transport.toggle();
        rack.sequence.transport(transport);
        rack.render(&mut [0.; 801]);
        rack.output.port.0
    }

    #[test]
    fn cutting_a_clip_discards_an_unheard_attack_and_its_preceding_slide() {
        const CUT: [Event; 7] = [
            Event::new(0, MidiMessage::On(FROM)).expect("valid MIDI"),
            Event::new(6, MidiMessage::Off(FROM.number)).expect("valid MIDI"),
            Event::new(8, MidiMessage::On(FROM)).expect("valid MIDI"),
            Event::new(15, MidiMessage::Control(SLIDE_CC, 127)).expect("valid MIDI"),
            Event::new(16, MidiMessage::On(TO)).expect("valid MIDI"),
            Event::new(17, MidiMessage::Off(FROM.number)).expect("valid MIDI"),
            Event::new(22, MidiMessage::Off(TO.number)).expect("valid MIDI"),
        ];
        for outgoing in [BassEdit::Inherit, BassEdit::Rest] {
            let mut lane = Lane::new(Bank::Tb303Low);
            lane.clips[0] = Clip {
                events: &CUT,
                ..SOURCE
            };
            lane.lengths[0] = 2;
            lane.patterns[0][1] = Edit::INHERIT.with_bass(outgoing);
            let mut events = Vec::new();
            for tick in 0..=22 {
                lane.advance(0, &mut |_, msg| {
                    if tick >= 16 {
                        events.push((tick, msg));
                    }
                });
            }
            // If the last step is erased, its skipped release must not
            // suppress the next repetition's release of that same pitch.
            let mut expected = Vec::new();
            if outgoing == BassEdit::Inherit {
                expected.push((16, MidiMessage::Off(FROM.number)));
            }
            expected.extend([
                (16, MidiMessage::Control(SLIDE_CC, 0)),
                (16, MidiMessage::On(FROM)),
                (22, MidiMessage::Off(FROM.number)),
            ]);
            assert_eq!(events, expected);
        }
    }

    #[test]
    fn removing_a_slide_masks_factory_cc102_only_for_the_retrigger() {
        let mut lane = Lane::new(Bank::Tb303Low);
        lane.clips[0] = SOURCE;
        lane.patterns[0][0] = Edit::INHERIT.with_bass(BassEdit::Play {
            note: FROM,
            gate: 8,
            slide: false,
        });
        let mut slide = 0;
        let mut attacks = Vec::new();
        for _ in 0..=8 {
            lane.advance(0, &mut |_, msg| match msg {
                MidiMessage::Control(SLIDE_CC, value) => slide = value,
                MidiMessage::On(note) => attacks.push((note, slide)),
                _ => {}
            });
        }
        assert_eq!(attacks, [(FROM, 0), (TO, 0)]);
        assert_eq!(slide, 127);
    }

    #[test]
    fn editing_either_end_of_a_factory_slide_preserves_midi_gate_ownership() {
        use BassEdit::{Inherit, Play, Rest};
        let attack = (0, [0x90, FROM.number, FROM.velocity]);
        let release = (400, [0x80, FROM.number, 64]);
        let next = (400, [0x90, TO.number, TO.velocity]);
        let end = (700, [0x80, TO.number, 64]);
        assert_eq!(routed(Inherit, Inherit), [attack, next, release, end]);
        assert_eq!(routed(Inherit, Rest), [attack, release]);

        // A full gate with slide disabled must retrigger even when the
        // underlying clip sets CC102 on the transition.
        let detached = Play {
            note: FROM,
            gate: 8,
            slide: false,
        };
        assert_eq!(routed(detached, Inherit), [attack, release, next, end]);

        // The inherited pitch's off at tick nine cannot close a same-key
        // tie early or send an unmatched note-off to the external synth.
        let tied = Play {
            note: FROM,
            gate: 5,
            slide: false,
        };
        assert_eq!(
            routed(Inherit, tied),
            [attack, (650, [0x80, FROM.number, 64])]
        );
    }
}
