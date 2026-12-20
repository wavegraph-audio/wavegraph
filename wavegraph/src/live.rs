//! Play named loops on one audio timeline. Each name routes to one independent
//! instrument instance. Prepare parts outside the callback and keep them alive
//! for the performance. Rendering borrows them and never allocates.
//!
//! A replacement starts at its own beat zero on the requested boundary.
//! Other players keep their phase. Commands are applied before old events at
//! that boundary, so a replaced loop cannot sneak in one last downbeat.
//!
//! ```
//! use wavegraph::{BUILTINS, Beat, BeatDuration, Clock, Phrase};
//! use wavegraph::live::{Part, Performance, When};
//!
//! let bass = BUILTINS.find("tb303").expect("bass");
//! let riff = Phrase::new(BeatDuration::whole(4))
//!     .accent(Beat::ZERO, 36, BeatDuration::whole(1))?;
//! let a = Part::new(&riff, bass)?;
//! let b = Part::new(&riff.transpose(7)?, bass)?;
//! let mut live = Performance::new(Clock::new(44_100, 1), [("acid", bass)])?;
//! live.launch("acid", &a, When::Now)?;
//! live.render(128, |frame, name, input| {
//!     // Route input to the instance named by name at this frame offset.
//! });
//! live.launch("acid", &b, When::Bar)?;
//! assert!(live.status("acid")?.pending.is_some());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::{BeatDuration, Clock, MidiMessage, Phrase, PhraseError, Timed, compile_phrase};
use alloc::vec::Vec;
use core::fmt;
use wavegraph_instrument::{InstrumentDefinition, Message, Notes};
use wavegraph_sequencer::TICKS_PER_BEAT;

mod cursor;
use cursor::Cursor;

/// A loop compiled for a catalog instrument. The final rest is part of the cycle.
#[derive(Debug)]
pub struct Part {
    kind: &'static str,
    length: BeatDuration,
    events: Vec<Timed<Message>>,
}

impl Part {
    /// Bind a phrase and distinguish clip automation from manual changes.
    /// Native parameter writes persist. Clip controls end on stop or replacement.
    ///
    /// # Errors
    /// Rejects zero length and any error from [`compile_phrase`].
    pub fn new(phrase: &Phrase, instrument: &InstrumentDefinition) -> Result<Self, PhraseError> {
        if phrase.length() == BeatDuration::ZERO {
            return Err(PhraseError::Range);
        }
        let mut events = compile_phrase(phrase, instrument)?;
        // As in the step player, interpret CC102 locally on a bass part.
        // A manual note must never inherit a loop's slide latch.
        let mut slide = false;
        for event in &mut events {
            match event.value {
                Message::Midi(MidiMessage::Control(cc, value)) => {
                    if matches!(instrument.notes, Notes::Bass)
                        && cc == wavegraph_303::tb03::SLIDE_CC
                    {
                        slide = value >= 64;
                    }
                    event.value = Message::ClipControl(cc, value);
                }
                Message::Midi(MidiMessage::On(note)) if slide => event.value = Message::Slide(note),
                _ => {}
            }
        }
        Ok(Self {
            kind: instrument.kind,
            length: phrase.length(),
            events,
        })
    }
}

/// Boundary on the shared timeline, including the next frame if it is due.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum When {
    /// The next frame rendered.
    Now,
    /// The next quarter note.
    Beat,
    /// The next four-beat downbeat.
    Bar,
}

/// A queued edit to one named player.
#[derive(Clone, Copy, Debug)]
pub enum Change<'a> {
    /// Start or replace a part from the beginning.
    Launch(&'a Part),
    /// Stop and release the player's keys.
    Stop,
}

/// The playing part and the latest uncommitted change.
#[derive(Clone, Copy, Debug)]
pub struct Status<'a> {
    /// Part currently running, even during its rests.
    pub active: Option<&'a Part>,
    /// Boundary and edit waiting to be rendered.
    pub pending: Option<(When, Change<'a>)>,
}

/// A request rejected before it could change playback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveError {
    /// Player names must be nonempty and unique.
    Name,
    /// No instrument has this name.
    Unknown,
    /// The part was prepared for a different instrument kind.
    Instrument,
    /// The cycle would be shorter than one sample at maximum tempo.
    TooShort,
    /// Invalid note, velocity, or controller, or a channel mode command.
    Midi,
}

impl fmt::Display for LiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Name => "empty or duplicate player name",
            Self::Unknown => "unknown player",
            Self::Instrument => "part was compiled for a different instrument",
            Self::TooShort => "loop shorter than a frame at 300 BPM",
            Self::Midi => "invalid live MIDI input",
        })
    }
}

impl core::error::Error for LiveError {}

#[derive(Clone, Copy, Debug)]
struct Pending<'a> {
    at: u128,
    when: When,
    change: Change<'a>,
}

#[derive(Clone, Copy, Debug)]
struct Player<'a> {
    name: &'a str,
    kind: &'static str,
    active: Option<Cursor<'a>>,
    pending: Option<Pending<'a>>,
    played: u128,
    manual: u128,
}

/// A fixed set of independently addressable instruments. Only the audio
/// owner advances time. Pause by skipping calls to [`render`](Self::render).
#[derive(Clone, Copy, Debug)]
pub struct Performance<'a, const N: usize> {
    players: [Player<'a>; N],
    clock: Clock,
    beat: u128,
    phase: u128,
    previous: Option<u128>,
}

impl<'a, const N: usize> Performance<'a, N> {
    /// Start a fresh timeline at the clock's sample rate and tempo.
    ///
    /// # Errors
    /// Returns [`LiveError::Name`] for empty or duplicate names.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "One beat is 32 ticks with a u32 threshold each."
    )]
    pub fn new(
        clock: Clock,
        routes: [(&'a str, &InstrumentDefinition); N],
    ) -> Result<Self, LiveError> {
        for (i, (name, _)) in routes.iter().enumerate() {
            if name.is_empty() || routes[..i].iter().any(|(other, _)| other == name) {
                return Err(LiveError::Name);
            }
        }
        let players = routes.map(|(name, instrument)| Player {
            name,
            kind: instrument.kind,
            active: None,
            pending: None,
            played: 0,
            manual: 0,
        });
        Ok(Self {
            players,
            clock,
            phase: 0,
            previous: None,
            beat: u128::from(clock.phase().1) * u128::from(TICKS_PER_BEAT),
        })
    }

    /// Change the speed of all players and pending launches without moving their targets.
    pub fn set_tempo(&mut self, bpm: u16) {
        self.clock.set_tempo(bpm);
    }

    fn index(&self, name: &str) -> Result<usize, LiveError> {
        self.players
            .iter()
            .position(|p| p.name == name)
            .ok_or(LiveError::Unknown)
    }

    /// Inspect a named player without advancing the transport.
    ///
    /// # Errors
    /// Returns [`LiveError::Unknown`] for an unregistered name.
    pub fn status(&self, name: &str) -> Result<Status<'a>, LiveError> {
        let player = &self.players[self.index(name)?];
        Ok(Status {
            active: player.active.as_ref().map(|c| c.part),
            pending: player.pending.map(|p| (p.when, p.change)),
        })
    }

    /// Start or replace a loop. A valid request supersedes any pending edit.
    ///
    /// # Errors
    /// Rejects unknown names, instrument mismatches, and sub-sample cycles.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Both products fit in 69 bits, a 37-bit beat times a u32."
    )]
    pub fn launch(&mut self, name: &str, part: &'a Part, when: When) -> Result<(), LiveError> {
        let index = self.index(name)?;
        if self.players[index].kind != part.kind {
            return Err(LiveError::Instrument);
        }

        // Bound the callback to at most one wrap per frame, even after a
        // tempo change. Compare the rational cycle to one frame by scaling
        // both sides by the cycle's denominator.
        let mut fastest = self.clock;
        fastest.set_tempo(300);
        if self.beat * u128::from(part.length.numerator())
            < u128::from(fastest.increment()) * u128::from(part.length.denominator())
        {
            return Err(LiveError::TooShort);
        }
        self.queue(index, when, Change::Launch(part));
        Ok(())
    }

    /// Release this part at the boundary. Other players and manual keys continue.
    ///
    /// # Errors
    /// Returns [`LiveError::Unknown`] for an unregistered name.
    pub fn stop(&mut self, name: &str, when: When) -> Result<(), LiveError> {
        self.queue(self.index(name)?, when, Change::Stop);
        Ok(())
    }

    /// Discard a queued edit, leaving the currently playing part alone.
    ///
    /// # Errors
    /// Returns [`LiveError::Unknown`] for an unregistered name.
    pub fn cancel(&mut self, name: &str) -> Result<(), LiveError> {
        let index = self.index(name)?;
        self.players[index].pending = None;
        Ok(())
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The grid is positive and rounding a transport position up adds at most one 39-bit bar."
    )]
    fn queue(&mut self, index: usize, when: When, change: Change<'a>) {
        // A nonintegral boundary can fall between the last rendered sample
        // and the next one. The first multiple strictly after the last
        // sample is still eligible, including at the start of a new block.
        let at = match when {
            When::Now => self.phase,
            When::Beat | When::Bar => {
                let grid = if when == When::Beat {
                    self.beat
                } else {
                    4 * self.beat
                };
                self.previous.map_or(0, |last| (last / grid + 1) * grid)
            }
        };
        self.players[index].pending = Some(Pending { at, when, change });
    }

    /// Deliver an immediate keyboard or controller action to one instrument.
    /// Two sources holding one key share a gate until the final release.
    ///
    /// # Errors
    /// Rejects an unknown name, malformed MIDI, or channel mode commands.
    pub fn input(
        &mut self,
        name: &str,
        input: MidiMessage,
        mut emit: impl FnMut(Message),
    ) -> Result<(), LiveError> {
        let index = self.index(name)?;
        if input.encode(0).is_none() || matches!(input, MidiMessage::Control(120.., _)) {
            return Err(LiveError::Midi);
        }
        let p = &mut self.players[index];
        deliver(Message::Midi(input), &mut p.manual, p.played, &mut emit);
        Ok(())
    }

    /// Route all actions in frame order. Ties across players follow route
    /// order. The sink must accept every action, including boundary releases.
    /// A zero-frame block leaves pending changes untouched.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "A frame advances by a positive u32 increment. A block spans at most usize::MAX frames and elapsed phase has 128 bits."
    )]
    pub fn render(&mut self, frames: usize, mut emit: impl FnMut(usize, &'a str, Message)) {
        let increment = u128::from(self.clock.increment());
        let mut frame = 0;
        while frame < frames {
            let mut span = frames - frame;
            for player in &mut self.players {
                let name = player.name;
                let next =
                    player.advance(self.phase, self.beat, |message| emit(frame, name, message));
                // The first sample at or after the next deadline is the
                // ceiling of the remaining phase divided by phase per frame.
                if let Some(at) = next {
                    let wait = (at - self.phase).div_ceil(increment);
                    span = span.min(usize::try_from(wait).unwrap_or(usize::MAX));
                }
            }
            self.phase += span as u128 * increment;
            self.previous = Some(self.phase - increment);
            frame += span;
        }
    }
}

impl Player<'_> {
    fn advance(&mut self, now: u128, beat: u128, mut emit: impl FnMut(Message)) -> Option<u128> {
        if let Some(pending) = self.pending.filter(|p| p.at <= now) {
            // Several targets can fall on this sample. Finish only those
            // strictly before the change, then retire the outgoing voice.
            self.drain(pending.at, beat, &mut emit);
            if self.active.take().is_some() {
                let mut keys = self.played & !self.manual;
                while keys != 0 {
                    let key = u8::try_from(keys.trailing_zeros()).expect("at most 127");
                    keys &= !(1u128 << key);
                    emit(Message::Midi(MidiMessage::Off(key)));
                }
                self.played = 0;
                emit(Message::EndClip);
            }
            if let Change::Launch(part) = pending.change {
                self.active = Some(Cursor::new(part, pending.at, beat));
            }
            self.pending = None;
        }
        self.drain(now.saturating_add(1), beat, &mut emit);
        self.active
            .as_ref()
            .and_then(|c| c.due)
            .into_iter()
            .chain(self.pending.map(|p| p.at))
            .min()
    }

    fn drain(&mut self, before: u128, beat: u128, emit: &mut impl FnMut(Message)) {
        if let Some(cursor) = &mut self.active {
            while cursor.due.is_some_and(|at| at < before) {
                deliver(cursor.take(beat), &mut self.played, self.manual, emit);
            }
        }
    }
}

// This instrument accepts note-offs by pitch, so the final owner of a key
// closes it. A bit per MIDI key is sufficient because a compiled part never
// contains two overlapping gates on that key.
fn deliver(message: Message, owned: &mut u128, other: u128, emit: &mut impl FnMut(Message)) {
    match message {
        Message::Midi(MidiMessage::On(note)) | Message::Slide(note) => {
            let bit = 1u128 << note.number;
            *owned |= bit;
            if other & bit != 0 {
                return;
            }
        }
        Message::Midi(MidiMessage::Off(key)) => {
            let bit = 1u128 << key;
            if *owned & bit == 0 {
                return;
            }
            *owned &= !bit;
            if other & bit != 0 {
                return;
            }
        }
        _ => {}
    }
    emit(message);
}
