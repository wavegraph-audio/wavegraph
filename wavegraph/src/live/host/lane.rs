//! One live player borrows the transport of the graph containing its voice.
//! The programmed sequence advances even while the player owns the outlet.

use super::{Edit, LoopStatus, Pending, Player, Submission, deadline};
use crate::{Clock, MidiMessage, nodes::Message, sequencer::Sequence};
use core::ops::Range;
use wavegraph_instrument::Message as Input;
use wavegraph_sequencer::TICKS_PER_BEAT;

/// Absolute musical position in the same units as the host tick accumulator.
/// Retain the previous sample across tempo changes for boundary rounding.
#[derive(Clone, Copy, Default)]
pub(crate) struct Timeline {
    phase: u128,
    previous: Option<u128>,
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "A tick threshold is u32 and a beat is 32 ticks."
)]
fn beat(source: Clock) -> u128 {
    u128::from(source.phase().1) * u128::from(TICKS_PER_BEAT)
}

impl Timeline {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "A positive frame count times a u32 increment fits in the u128 timeline."
    )]
    pub(crate) fn advance(&mut self, frames: usize, source: Clock) {
        if frames != 0 {
            let increment = u128::from(source.increment());
            self.phase += frames as u128 * increment;
            self.previous = Some(self.phase - increment);
        }
    }
}

pub(crate) struct Lane(Player<Submission>);

impl Lane {
    pub(crate) fn new() -> Self {
        Self(Player::new())
    }

    pub(crate) fn active(&self) -> bool {
        self.0.active.is_some()
    }

    pub(crate) fn status(&self) -> LoopStatus {
        LoopStatus {
            active: self.0.active.as_ref().map(|c| c.part.revision),
            pending: self
                .0
                .pending
                .as_ref()
                .map(|p| (p.when, p.part.as_ref().map(|s| s.revision))),
        }
    }

    pub(crate) fn queue(&mut self, edit: Edit, time: Timeline, source: Clock) {
        let (part, when) = match edit {
            Edit::Launch(part, when) => (Some(part), when),
            Edit::Stop(when) => (None, when),
            Edit::Cancel => {
                self.0.pending = None;
                return;
            }
        };
        let at = deadline(when, time.phase, time.previous, beat(source));
        self.0.pending = Some(Pending { at, when, part });
    }

    // A manual note can predate the first launch. Always remember its key,
    // suppressing only the edges shared with a sounding loop.
    pub(crate) fn command(&mut self, message: Message, mut emit: impl FnMut(Message)) -> bool {
        let p = &mut self.0;
        match message {
            Message::Start => {
                // An edit armed while stopped is due on the first sample.
                // Keep the active revision separate so a following Cancel
                // can only withdraw the edit, never the transport restart.
                if let Some(pending) = &mut p.pending {
                    pending.at = 0;
                }
                p.manual = 0;
                p.played = 0;
            }
            Message::Stop => *p = Player::new(),
            Message::Pause => p.release(|input| emit(map(input))),
            Message::Midi(midi) | Message::Instrument(Input::Midi(midi)) => match midi {
                MidiMessage::On(note) => {
                    let key = 1u128 << note.number;
                    p.manual |= key;
                    return p.played & key == 0;
                }
                MidiMessage::Off(number) => {
                    let key = 1u128 << number;
                    p.manual &= !key;
                    return p.played & key == 0;
                }
                MidiMessage::Control(120 | 123, _) => {
                    p.manual = 0;
                    p.played = 0;
                }
                _ => {}
            },
            _ => {}
        }
        true
    }

    /// Dispatch a half-open span before the next programmed tick. The player
    /// handles each tie in sender order before the pattern gets its turn.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Spans stay within one block. The transport increment is positive and deadlines strictly increase."
    )]
    pub(crate) fn render(
        &mut self,
        sequence: &mut Sequence,
        time: Timeline,
        source: Clock,
        span: Range<usize>,
        mut emit: impl FnMut(usize, Message),
    ) {
        let p = &mut self.0;
        let increment = u128::from(source.increment());
        let mut frame = span.start;
        // Only a fresh Play has no previous sample. Rewind the surviving
        // part on that clock before deciding which downbeat to sound.
        if frame == 0
            && time.previous.is_none()
            && let Some(cursor) = p.active.take()
        {
            p.active = Some(crate::live::Cursor::new(cursor.part, 0, beat(source)));
        }
        while frame < span.end && (p.active.is_some() || p.pending.is_some()) {
            let now = time.phase + frame as u128 * increment;
            if let Some(edit) = p.pending.as_ref().filter(|e| e.at <= now) {
                if p.active.is_none() && edit.part.is_some() {
                    // Release the pattern's keys before the incoming attack.
                    // The pattern cursor keeps moving under the live loop.
                    sequence.pause(|message| {
                        if !matches!(message, Message::Midi(MidiMessage::Off(n)) if p.manual & (1u128 << n) != 0) {
                            emit(frame, message);
                        }
                    });
                    emit(frame, Message::EndClip);
                } else if p.active.is_some() && edit.part.is_none() {
                    // Forget gates struck while the pattern was inaudible.
                    sequence.pause(|_| {});
                }
            }
            let Some(next) = p.advance(now, beat(source), |m| emit(frame, map(m))) else {
                break;
            };
            // The first reachable sample is ceil((deadline-origin)/step).
            // Only convert to usize after limiting the wait to this block.
            frame = usize::try_from((next - time.phase).div_ceil(increment)).unwrap_or(span.end);
        }
    }
}

// Keep clip routing visible to the mixer's existing strip automation.
fn map(input: Input) -> Message {
    match input {
        Input::Midi(m) => Message::Midi(m),
        Input::Slide(n) => Message::Slide(n),
        Input::ClipControl(cc, value) => Message::ClipControl(cc, value),
        Input::EndClip => Message::EndClip,
        other => Message::Instrument(other),
    }
}
