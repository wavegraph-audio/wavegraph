//! Move one owned value at a time between a synchronous renderer and its host.
//!
//! Give one task or core the [`Sender`] and the other the [`Receiver`].
//! [`Sender::try_send`] and [`Receiver::try_recv`] return immediately,
//! without allocating, waiting for a peer, or calling a task waker.
//! A failed send returns the original value.
//!
//! # Lending a render buffer
//!
//! A worker can keep a [`Patch`](crate::bytecode::Patch) and its oscillator
//! state across blocks. Send it a frame number and an exclusive buffer
//! reference through one mailbox. Return both through a second mailbox.
//! The samples stay in the same memory throughout the round trip.
//!
//! ```
//! use wavegraph_dsp::mailbox::Mailbox;
//!
//! let mut samples = [0.0_f32; 128];
//! let mut jobs = Mailbox::new();
//! let mut done = Mailbox::new();
//! let (mut submit, mut receive) = jobs.split();
//! let (mut complete, mut collect) = done.split();
//!
//! // The host lends the buffer for frames 128 through 255.
//! submit.try_send((128_u64, &mut samples)).expect("empty job slot");
//!
//! // The job slot is free as soon as the worker takes the job.
//! // The worker still owns the only mutable reference to the buffer.
//! let (first_frame, block) = receive.try_recv().expect("job");
//! block.fill(0.25);
//! complete.try_send((first_frame, block)).expect("empty return slot");
//!
//! // The host can use the samples again through the returned reference.
//! let (frame, block) = collect.try_recv().expect("finished block");
//! assert_eq!(frame, 128);
//! assert_eq!(block[0], 0.25);
//! ```
//!
//! If the output now needs frame 256, the returned audio is one block
//! late. The host can reclaim the buffer and discard the audio. A deadline
//! alone cannot reclaim a buffer still held by the worker.
//!
//! Both cores must access the same coherent memory. A CPU-only mailbox does
//! not perform cache maintenance for a DMA device.

use core::{
    fmt,
    sync::atomic::{AtomicUsize, Ordering, fence},
};
use heapless::spsc::{Consumer, Producer, Queue};

/// Storage for a one-item, single-producer, single-consumer channel.
#[derive(Debug)]
pub struct Mailbox<T> {
    // In a heapless ring, head == tail means empty. Reserving one entry
    // prevents a full ring from looking empty. Two entries hold one job.
    queue: Queue<T, 2>,
    state: Publication,
}

impl<T: Send> Mailbox<T> {
    /// Create an empty mailbox.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            queue: Queue::new(),
            state: Publication(AtomicUsize::new(0)),
        }
    }

    /// Borrow the unique sender and receiver. A value still in the mailbox
    /// when the endpoints are dropped is available after splitting it again.
    pub fn split(&mut self) -> (Sender<'_, T>, Receiver<'_, T>) {
        let (producer, consumer) = self.queue.split();
        (
            Sender {
                producer,
                state: &self.state,
            },
            Receiver {
                consumer,
                state: &self.state,
            },
        )
    }
}

impl<T: Send> Default for Mailbox<T> {
    fn default() -> Self {
        Self::new()
    }
}

// The queue moves T. This word tells the peer when the whole queue
// operation has finished. Only the sender changes 0 (empty) to 1 (full)
// and only the receiver changes 1 to 0. With one endpoint of each kind,
// nobody else can take the same turn between ready() and set().
//
// Some weakly ordered embedded targets lower acquire/release word
// operations to plain loads and stores. A fence after enqueue alone
// cannot order the payload and index stores inside it. Publishing a
// separate word lets the receiver check for both before touching the ring.
#[derive(Debug)]
struct Publication(AtomicUsize);

impl Publication {
    #[inline]
    fn ready(&self, full: bool) -> bool {
        if self.0.load(Ordering::Acquire) != usize::from(full) {
            return false;
        }

        // An acquire that reads the peer's release observes its preceding
        // queue accesses. Keep the explicit barrier on the successful path.
        fence(Ordering::SeqCst);
        true
    }

    #[inline]
    fn set(&self, full: bool) {
        // Order the completed enqueue or dequeue before publishing the
        // new turn, then keep subsequent accesses after the publication.
        fence(Ordering::SeqCst);
        self.0.store(usize::from(full), Ordering::Release);
        fence(Ordering::SeqCst);
    }
}

/// The sole sender of a mailbox.
pub struct Sender<'a, T> {
    producer: Producer<'a, T>,
    state: &'a Publication,
}

impl<T> fmt::Debug for Sender<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sender").finish_non_exhaustive()
    }
}

impl<T> Sender<'_, T> {
    /// Transfer ownership immediately if the slot is free.
    ///
    /// # Errors
    /// Returns the original value if the receiver has not taken its predecessor.
    #[inline]
    pub fn try_send(&mut self, value: T) -> Result<(), T> {
        if !self.state.ready(false) {
            return Err(value);
        }

        // Publish only after enqueue has moved the value into the ring.
        self.producer.enqueue(value)?;
        self.state.set(true);
        Ok(())
    }
}

/// The sole receiver of a mailbox.
pub struct Receiver<'a, T> {
    consumer: Consumer<'a, T>,
    state: &'a Publication,
}

impl<T> fmt::Debug for Receiver<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Receiver").finish_non_exhaustive()
    }
}

impl<T> Receiver<'_, T> {
    /// Take the published value, or return immediately if the slot is empty.
    #[inline]
    pub fn try_recv(&mut self) -> Option<T> {
        if !self.state.ready(true) {
            return None;
        }

        // Release the slot as soon as the move completes. The receiver
        // can spend the rest of the block processing the value locally.
        let value = self.consumer.dequeue()?;
        self.state.set(false);
        Some(value)
    }
}
