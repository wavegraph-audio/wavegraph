//! Await a program change while a host continues to render synchronously.
//!
//! Suppose a musician holds a note while an editor routes the synth through
//! a half-gain stage. [`Patch::replace`] keeps the oscillator running. When
//! can the editor say which frame first went to the output at half gain?
//!
//! # Following an edit to the output
//!
//! [`EditQueue::split`] gives the editor a [`Controller`] and the renderer
//! a [`Host`]. The editor awaits [`Controller::commit`] with a decoded program
//! reference or a small preset ID. The host applies the edit between blocks
//! and tags each block with the [`Revision`] returned by [`Host::begin_block`].
//! Several blocks can share a revision. The host tracks their start frames
//! separately and calls [`Host::submitted`] only when the output accepts one.
//!
//! For a three-frame block starting at frame `n`, the next block starts at
//! `n + 3`. Suppose the first half-gain block misses its deadline.
//!
//! | First frame | Program | Effect on the pending edit |
//! | --- | --- | --- |
//! | 0 | Original | Even if this block arrives late, its revision cannot confirm the edit. |
//! | 3 | Half gain | Rendering advances the oscillator. The edit stays pending. |
//! | 6 | Half gain | The output accepts the block. The receipt gives `first_frame = 6`. |
//!
//! [`Applied::first_frame`] is on the host's timeline. Any time the device
//! spends buffering the samples before playback is outside this protocol.
//!
//! The application supplies its `critical-section` implementation and an
//! interrupt-safe task waker if the host runs in an interrupt handler.
//!
//! [`Patch::replace`]: crate::bytecode::Patch::replace

use crate::bytecode;
use core::{
    cell::RefCell,
    future::poll_fn,
    mem,
    task::{Poll, Waker},
};
use critical_section::Mutex;

/// Identifies the program used to render a block within one host session.
/// Compare for equality. The counter starts at zero for the initial program
/// and wraps after `2^64` successful replacements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Revision(u64);

/// The first block accepted by the output using the requested program.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Applied {
    /// Revision returned by [`Host::begin_block`] for this edit.
    pub revision: Revision,
    /// First sample frame of that block on the host's render timeline.
    pub first_frame: u64,
}

/// Why an edit could not take effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommitError {
    /// The host rejected the replacement and kept the previous program.
    Rejected(bytecode::Error),
    /// The host was dropped before it confirmed the edit.
    Closed,
}

// One slot holds both the request and the reply. The controller can
// queue a plan in an Idle or Finished slot. The host changes Queued to
// Rendering before calling the application. Only a rejection or an
// accepted block produces Finished. A missed block leaves it Rendering.
#[derive(Debug)]
enum Slot<P> {
    Idle,
    Queued(P),
    Rendering,
    Finished(Result<Applied, CommitError>),
}

#[derive(Debug)]
struct State<P> {
    slot: Slot<P>,
    waiter: Option<Waker>,
    closed: bool,
}

/// Caller-owned storage for one outstanding edit and its receipt.
#[derive(Debug)]
pub struct EditQueue<P> {
    state: Mutex<RefCell<State<P>>>,
}

impl<P> EditQueue<P> {
    /// Create an empty queue. Use a small, copyable program handle for `P`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(RefCell::new(State {
                slot: Slot::Idle,
                waiter: None,
                closed: false,
            })),
        }
    }

    /// Start a render session with revision zero representing the initial program.
    pub fn split(&mut self) -> (Controller<'_, P>, Host<'_, P>) {
        *self = Self::new();
        (
            Controller { queue: self },
            Host {
                queue: self,
                revision: Revision(0),
                awaiting_output: false,
            },
        )
    }

    fn with<R>(&self, f: impl FnOnce(&mut State<P>) -> R) -> R {
        critical_section::with(|cs| f(&mut self.state.borrow_ref_mut(cs)))
    }

    fn update_and_wake(&self, update: impl FnOnce(&mut State<P>)) {
        // Publish the outcome and detach its waiter together. Waking a
        // task may run executor code, so release the queue borrow first.
        let waiter = self.with(|state| {
            update(state);
            state.waiter.take()
        });

        if let Some(waiter) = waiter {
            waiter.wake();
        }
    }
}

impl<P> Default for EditQueue<P> {
    fn default() -> Self {
        Self::new()
    }
}

/// Control-task endpoint of an [`EditQueue`].
#[derive(Debug)]
pub struct Controller<'a, P> {
    queue: &'a EditQueue<P>,
}

impl<P: Copy> Controller<'_, P> {
    /// Queue a replacement and await its first accepted output block.
    ///
    /// Dropping the future while it waits for space abandons this request.
    /// Once queued, the edit stays in flight even if the future is dropped.
    /// A subsequent commit waits for that edit to finish and discards its
    /// receipt before reusing the slot.
    ///
    /// # Errors
    /// Returns the host's replacement error or [`CommitError::Closed`].
    pub async fn commit(&mut self, plan: P) -> Result<Applied, CommitError> {
        // The mutable borrow allows only one live commit. If this future
        // has not sent a plan yet, a finished receipt belongs to an earlier
        // future. Once sent, only this future can own the result.
        let mut sent = false;
        poll_fn(|cx| {
            // Clone before entering the critical section. The swap below
            // moves any old waker out so its destructor also runs outside.
            let mut waiter = Some(cx.waker().clone());
            self.queue.with(|state| {
                // A completed receipt survives the host closing between
                // the wake and this poll. Check for it before closed.
                match state.slot {
                    Slot::Finished(result) if sent => return Poll::Ready(result),
                    _ if state.closed => return Poll::Ready(Err(CommitError::Closed)),
                    Slot::Idle | Slot::Finished(_) => {
                        state.slot = Slot::Queued(plan);
                        sent = true;
                    }
                    Slot::Queued(_) | Slot::Rendering => {}
                }

                // Check the slot and register the waiter under one lock.
                // Otherwise the host could finish between those operations,
                // leaving this task asleep with its result already available.
                mem::swap(&mut state.waiter, &mut waiter);
                Poll::Pending
            })
        })
        .await
    }
}

/// Render-side endpoint. Its methods complete synchronously.
#[derive(Debug)]
pub struct Host<'a, P> {
    queue: &'a EditQueue<P>,
    revision: Revision,
    awaiting_output: bool,
}

impl<P: Copy> Host<'_, P> {
    /// Apply at most one edit at a block boundary and return the active revision.
    /// Tag the rendered block with this revision. The callback runs outside
    /// the critical section and should preserve the active program on error,
    /// as [`Patch::replace`](crate::bytecode::Patch::replace) does.
    /// Successful edits increment the session's wrapping revision counter.
    pub fn begin_block(
        &mut self,
        apply: impl FnOnce(P) -> Result<(), bytecode::Error>,
    ) -> Revision {
        // Reserve the slot across the callback, but hold the critical
        // section only long enough to copy out the plan and mark it taken.
        let plan = self.queue.with(|state| match state.slot {
            Slot::Queued(plan) => {
                state.slot = Slot::Rendering;
                Some(plan)
            }
            _ => None,
        });

        // Rejection is final at this boundary. Success changes the tag
        // now, but the receipt still needs an accepted block's frame.
        if let Some(plan) = plan {
            match apply(plan) {
                Ok(()) => {
                    self.revision.0 = self.revision.0.wrapping_add(1);
                    self.awaiting_output = true;
                }
                Err(error) => self.finish(Err(CommitError::Rejected(error))),
            }
        }

        self.revision
    }

    /// Report an accepted block with its original revision and start frame.
    /// Skip missed or unsubmitted blocks. The host must check deadlines
    /// because even a late block can carry the current revision.
    pub fn submitted(&mut self, revision: Revision, first_frame: u64) {
        // Equality excludes blocks rendered before the switch. Clearing
        // the flag makes the first matching submission win even if more
        // blocks arrive before the controller polls again.
        if self.awaiting_output && revision == self.revision {
            self.awaiting_output = false;
            self.finish(Ok(Applied {
                revision,
                first_frame,
            }));
        }
    }

    fn finish(&self, result: Result<Applied, CommitError>) {
        self.queue
            .update_and_wake(|state| state.slot = Slot::Finished(result));
    }
}

impl<P> Drop for Host<'_, P> {
    fn drop(&mut self) {
        self.queue.update_and_wake(|state| state.closed = true);
    }
}
