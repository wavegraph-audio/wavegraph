//! Per-connection staging. Only completed uploads cross into host code.

use super::{Error, Request, Target, When, check_begin};
use alloc::vec::Vec;
use wavegraph_sequencer::{Beat, BeatDuration, PhraseEvent, Timed};

/// Host operation resulting from one valid live loop record.
#[derive(Debug)]
pub enum Action {
    /// Acknowledge the begin or chunk with [`super::Reply::Queued`].
    Accepted,
    /// Validate and bind the whole part before enqueueing it on the host.
    Launch {
        /// Assignment captured when the upload started.
        target: Target,
        /// Requested boundary relative to the completed submission.
        when: When,
        /// Length in quarter notes.
        length: BeatDuration,
        /// Ordered, unbound events. The host still checks gate pairing,
        /// supported notes, and native parameter domains.
        events: Vec<Timed<PhraseEvent>>,
    },
    /// Stop one loop.
    Stop(Target, When),
    /// Cancel the pending change to one loop.
    Cancel(Target),
    /// Read back one loop.
    Status(Target),
}

#[derive(Debug)]
struct Transfer {
    id: u32,
    target: Target,
    when: When,
    length: BeatDuration,
    count: usize,
    events: Vec<Timed<PhraseEvent>>,
}

/// Staging area for a single control connection. Drop it on disconnect
/// or malformed input. A new begin supersedes any incomplete transfer.
#[derive(Debug, Default)]
pub struct Upload(Option<Transfer>);

impl Upload {
    /// The assignment of the partial upload, if any.
    #[must_use]
    pub fn target(&self) -> Option<Target> {
        self.0.as_ref().map(|transfer| transfer.target)
    }

    /// Assemble decoded requests in order. Check the target's session,
    /// revision, and generation on the host before applying each action.
    ///
    /// # Errors
    /// Invalid continuations discard the entire upload. Allocation failure
    /// rejects the begin with [`Error::Busy`]. Playing parts are untouched.
    pub fn accept(&mut self, id: u32, request: Request) -> Result<Action, Error> {
        match request {
            Request::Begin {
                target,
                when,
                length,
                count,
            } => {
                self.0 = None;
                check_begin(length, count).map_err(|_| Error::Invalid)?;
                let count = usize::from(count);
                let mut events = Vec::new();
                events.try_reserve_exact(count).map_err(|_| Error::Busy)?;
                self.0 = Some(Transfer {
                    id,
                    target,
                    when,
                    length,
                    count,
                    events,
                });
                Ok(Action::Accepted)
            }
            Request::Chunk {
                upload,
                offset,
                events,
            } => {
                let mut t = self.0.take().ok_or(Error::Invalid)?;
                if t.id != upload || t.events.len() != usize::from(offset) {
                    return Err(Error::Invalid);
                }
                for &event in events.as_slice() {
                    if t.events.len() == t.count
                        || event.at > Beat::from(t.length)
                        || t.events.last().is_some_and(|prev| prev.at > event.at)
                    {
                        return Err(Error::Invalid);
                    }
                    t.events.push(event);
                }
                self.0 = Some(t);
                Ok(Action::Accepted)
            }
            Request::Commit { upload } => {
                let t = self.0.take().ok_or(Error::Invalid)?;
                if t.id != upload || t.events.len() != t.count {
                    return Err(Error::Invalid);
                }
                Ok(Action::Launch {
                    target: t.target,
                    when: t.when,
                    length: t.length,
                    events: t.events,
                })
            }
            Request::Stop(target, _) | Request::Cancel(target) => {
                if self.target() == Some(target) {
                    self.0 = None;
                }
                if let Request::Stop(_, when) = request {
                    Ok(Action::Stop(target, when))
                } else {
                    Ok(Action::Cancel(target))
                }
            }
            Request::Status(target) => Ok(Action::Status(target)),
        }
    }
}
