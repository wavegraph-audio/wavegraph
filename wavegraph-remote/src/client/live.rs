//! Command submission on the control thread. Share one deadline across
//! the entire transaction, but correlate every acknowledgement separately.

use super::{
    Client, Transport, controls::rejection, deadline, invalid, invalid_protocol, timed_out,
};
use crate::{
    protocol::{MAX_FRAME, MAX_PAYLOAD},
    v2::{
        Target,
        live::{self, CHUNK_EVENTS, Chunk, Reply, Request, Status, When},
    },
};
use core::time::Duration;
use std::{io, time::Instant};
use wavegraph_sequencer::Phrase;

impl<T: Transport> Client<T> {
    /// Compile a phrase, upload it to one instrument, and request a launch
    /// or replacement on the shared clock. Returns the submitted revision.
    /// Compare it to [`loop_status`](Self::loop_status) to observe playback.
    ///
    /// Each acknowledged chunk is private to this connection. Only the final
    /// commit requests playback. A timeout after sending commit can leave
    /// the outcome unknown, so inspect status before submitting another edit.
    ///
    /// # Errors
    /// Reports invalid or oversized phrases, stale targets, rejection by
    /// the host, a missed deadline, or a transport error.
    pub fn launch_loop(
        &mut self,
        target: Target,
        phrase: &Phrase,
        when: When,
        timeout: Duration,
    ) -> io::Result<u64> {
        let deadline = deadline(timeout)?;
        let events = phrase.compile().map_err(invalid_input)?;
        let count = u16::try_from(events.len()).map_err(invalid_input)?;
        self.queue_live(
            Request::Begin {
                target,
                when,
                length: phrase.length(),
                count,
            },
            deadline,
        )?;
        let upload = self.request;
        let mut offset = 0_u16;
        for slice in events.chunks(CHUNK_EVENTS) {
            let events = Chunk::new(slice).map_err(invalid_input)?;
            self.queue_live(
                Request::Chunk {
                    upload,
                    offset,
                    events,
                },
                deadline,
            )?;
            offset = offset.saturating_add(u16::try_from(slice.len()).map_err(invalid_input)?);
        }
        match self.live_request(Request::Commit { upload }, deadline)? {
            Reply::Launched(revision) => Ok(revision),
            _ => Err(invalid("expected a submitted loop revision")),
        }
    }

    /// Queue a stop for this instrument's loop, preserving manual notes.
    ///
    /// # Errors
    /// Reports stale targets, rejection, timeout, or transport failure.
    pub fn stop_loop(&mut self, target: Target, when: When, timeout: Duration) -> io::Result<()> {
        self.queue_live(Request::Stop(target, when), deadline(timeout)?)
    }

    /// Cancel this instrument's pending launch or stop.
    ///
    /// # Errors
    /// Reports stale targets, rejection, timeout, or transport failure.
    pub fn cancel_loop(&mut self, target: Target, timeout: Duration) -> io::Result<()> {
        self.queue_live(Request::Cancel(target), deadline(timeout)?)
    }

    /// Read the latest active and pending revisions for one instrument.
    ///
    /// # Errors
    /// Reports stale targets, rejection, timeout, or transport failure.
    pub fn loop_status(&mut self, target: Target, timeout: Duration) -> io::Result<Status> {
        match self.live_request(Request::Status(target), deadline(timeout)?)? {
            Reply::Status(status) => Ok(status),
            _ => Err(invalid("expected loop status")),
        }
    }

    fn queue_live(&mut self, request: Request, deadline: Instant) -> io::Result<()> {
        match self.live_request(request, deadline)? {
            Reply::Queued => Ok(()),
            _ => Err(invalid("expected loop acknowledgement")),
        }
    }

    fn live_request(&mut self, request: Request, deadline: Instant) -> io::Result<Reply> {
        let mut frame = [0; MAX_FRAME];
        let len = live::encode_request(self.next_request(), request, &mut frame)
            .map_err(invalid_input)?;
        if Instant::now() >= deadline {
            return Err(timed_out());
        }
        self.transport.send(&frame[..len])?;
        let bytes = self.receive_reply(deadline)?;
        match live::decode_reply(&bytes, &mut [0; MAX_PAYLOAD])
            .map_err(invalid_protocol)?
            .1
        {
            Reply::Error(error) => Err(rejection(error)),
            reply => Ok(reply),
        }
    }
}

fn invalid_input(error: impl core::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, error)
}
