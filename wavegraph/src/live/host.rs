//! Transfer validated parts from a host controller to the DSP worker.
//! Each bound instrument has a single player. Its name is resolved before
//! enqueueing so the audio thread only ever indexes the immutable graph.

use super::{LoopStatus, Part, Pending, Player, When, deadline};
use crate::{BeatDuration, Control, Phrase, PhraseEvent, Timed, editor::Command, engine::RATE};
use alloc::sync::Arc;
use core::borrow::Borrow;
use std::{io, sync::Mutex};
use wavegraph_audio::FRAMES;
use wavegraph_instrument::InstrumentDefinition;

mod lane;
pub(crate) use lane::{Lane, Timeline};

// One outgoing and one incoming burst can share a render block. Reserve
// space for a full set of key releases on pause or takeover and a second
// set on replacement, plus the corresponding clip-ownership changes.
const BURST: usize = 128;
pub(crate) const EXTRA_EVENTS: usize = 2 * BURST + 2 * (128 + 1);
const MAX_PART_EVENTS: usize = 4096;

#[derive(Debug, PartialEq)]
pub(crate) struct Submission {
    revision: u64,
    part: Arc<Part>,
}

impl Borrow<Part> for Submission {
    fn borrow(&self) -> &Part {
        &self.part
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Edit {
    Launch(Submission, When),
    Stop(When),
    Cancel,
}

// Retain a control-side owner before sending any part. The worker can
// release its reference on replacement, cancellation, or stop without
// ever running the Vec destructor. Reap on the next submission. Only
// queued, pending and playing parts (plus the last batch retired) survive.
// Session owns a Control until its worker has been joined.
#[derive(Debug, Default)]
struct Pool {
    last: u64,
    parts: Vec<Arc<Part>>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Submissions(Arc<Mutex<Pool>>);

fn invalid(error: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, error.to_string())
}

// Project into whole frames at the fastest transport speed. A slower
// clock can only reduce the number of edges that fit in a render block.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Beat denominators are positive. A u32 numerator times 8820 fits u64."
)]
fn check_density(part: &Part) -> io::Result<()> {
    const FASTEST: u64 = RATE as u64 * 60 / 300;
    let frame = |n: u32, d: u32| u64::from(n) * FASTEST / u64::from(d);
    let length = frame(part.length.numerator(), part.length.denominator());
    if length == 0 {
        return Err(invalid("loop shorter than one sample at 300 BPM"));
    }

    // A cycle shorter than a block may contribute both partial ends in
    // addition to the complete cycles. Rounding its length down is safe.
    let frames = FRAMES as u64;
    if length < frames {
        let copies = frames.div_ceil(length) + 1;
        if copies * part.events.len() as u64 > BURST as u64 {
            return Err(invalid("too many live events per block"));
        }
    } else {
        // A block can straddle one wrap. Budget half a burst for each
        // side. Check every sliding window, including a fractional start
        // that rounds the two endpoints a full block apart.
        let offset = |i: usize| {
            let at = part.events[i].at;
            frame(at.numerator(), at.denominator())
        };
        for end in BURST / 2..part.events.len() {
            if offset(end) - offset(end - BURST / 2) <= frames {
                return Err(invalid("too many live events per block"));
            }
        }
    }
    Ok(())
}

impl Control {
    fn loop_node(&self, target: &str) -> io::Result<u8> {
        self.graph
            .resolve(target)
            .map(|n| n.id)
            .ok_or_else(|| invalid("unknown instrument"))
    }

    fn loop_definition(&self, node: u8) -> io::Result<&InstrumentDefinition> {
        self.graph
            .nodes
            .get(usize::from(node))
            .and_then(|n| self.catalog.find(&n.kind))
            .ok_or_else(|| invalid("live loops need an instrument"))
    }

    /// Start or replace a live loop on a WGL alias or instrument instance.
    ///
    /// Compile on the caller's thread and queue the whole phrase atomically.
    /// Keep the returned revision to identify the change in [`Self::loop_status`].
    /// While the loop plays, the regular pattern advances silently. A live
    /// rest therefore silences the pattern without blocking manual playing.
    /// A stopped transport holds the launch for Play.
    ///
    /// # Errors
    /// Returns `InvalidInput` for an invalid target, phrase, or event density,
    /// `WouldBlock` for a full command queue, or `BrokenPipe` after shutdown.
    /// Rejection leaves both the playing loop and any pending edit intact.
    pub fn launch_loop(&self, target: &str, phrase: &Phrase, when: When) -> io::Result<u64> {
        let node = self.loop_node(target)?;
        self.launch_events(
            node,
            phrase.length(),
            phrase.compile().map_err(invalid)?,
            when,
        )
    }

    pub(crate) fn launch_events(
        &self,
        node: u8,
        length: BeatDuration,
        events: Vec<Timed<PhraseEvent>>,
        when: When,
    ) -> io::Result<u64> {
        if events.len() > MAX_PART_EVENTS {
            return Err(invalid("live loop exceeds 4096 events"));
        }
        let part =
            Part::from_events(length, events, self.loop_definition(node)?).map_err(invalid)?;
        check_density(&part)?;
        let part = Arc::new(part);
        let mut pool = self
            .submissions
            .0
            .lock()
            .map_err(|_| io::Error::other("live submissions poisoned"))?;
        pool.parts.retain(|part| Arc::strong_count(part) > 1);
        let revision = pool
            .last
            .checked_add(1)
            .ok_or_else(|| io::Error::other("live revision exhausted"))?;
        pool.parts.push(part.clone());
        let request = Submission { revision, part };
        self.enqueue(Command::Live(node, Edit::Launch(request, when)))?;
        pool.last = revision;
        Ok(revision)
    }

    /// Release this loop's notes at the chosen boundary and resume the
    /// underlying pattern in phase. Keys held manually remain down.
    ///
    /// # Errors
    /// Returns the target or queue errors of [`Self::launch_loop`].
    pub fn stop_loop(&self, target: &str, when: When) -> io::Result<()> {
        self.stop_loop_at(self.loop_node(target)?, when)
    }

    pub(crate) fn stop_loop_at(&self, node: u8, when: When) -> io::Result<()> {
        self.loop_definition(node)?;
        self.enqueue(Command::Live(node, Edit::Stop(when)))
    }

    /// Withdraw an uncommitted launch or stop. Committed changes stay in effect.
    ///
    /// # Errors
    /// Returns the target or queue errors of [`Self::launch_loop`].
    pub fn cancel_loop(&self, target: &str) -> io::Result<()> {
        self.cancel_loop_at(self.loop_node(target)?)
    }

    pub(crate) fn cancel_loop_at(&self, node: u8) -> io::Result<()> {
        self.loop_definition(node)?;
        self.enqueue(Command::Live(node, Edit::Cancel))
    }

    /// Inspect a loop as of the last submitted block. Before the first block
    /// both the active revision and pending edit are absent.
    ///
    /// # Errors
    /// Returns `InvalidInput` for an unknown target or a non-instrument.
    pub fn loop_status(&self, target: &str) -> io::Result<LoopStatus> {
        self.loop_status_at(self.loop_node(target)?)
    }

    pub(crate) fn loop_status_at(&self, node: u8) -> io::Result<LoopStatus> {
        self.loop_definition(node)?;
        Ok(self
            .accepted
            .borrow()
            .loops
            .get(usize::from(node))
            .copied()
            .unwrap_or_default())
    }
}
