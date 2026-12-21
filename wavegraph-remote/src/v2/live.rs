//! Live loop transactions on the v2 control stream.
//!
//! Each loop belongs to one [`Target`]. The client compiles a phrase into
//! ordered edges in beats, including native automation. A connection holds
//! at most one incomplete upload. Only a complete [`Request::Commit`] can
//! request playback. The host binds its events to the current instrument
//! and validates them before touching the render queue.
//!
//! The ordinary v2 Hello mask stays unchanged so older readers can still
//! negotiate parameter operations. Probe with [`Request::Status`]. See the
//! [protocol description](../../index.html#live-loop-records) for the layout.

use super::{Error, Target, VERSION};
use crate::protocol::{self, MAX_PAYLOAD, ProtocolError, Reader, Writer};
pub use wavegraph_core::midi::{MidiMessage, Note};
pub use wavegraph_sequencer::{
    Beat, BeatDuration, LoopStatus as Status, Phrase, PhraseEvent, Timed, When,
};

mod upload;
pub use upload::{Action, Upload};

/// Maximum count of compiled actions, including releases and automation.
pub const MAX_EVENTS: usize = 4096;

/// Each chunk starts with a four-byte upload ID and two-byte offset.
/// At most four 15-byte native edits fit in the 80-byte v2 payload.
pub const CHUNK_EVENTS: usize = (MAX_PAYLOAD - 6) / 15;

fn boundary(when: When) -> u8 {
    match when {
        When::Now => 1,
        When::Beat => 2,
        When::Bar => 3,
    }
}

fn decode_boundary(value: u8) -> Result<When, ProtocolError> {
    match value {
        1 => Ok(When::Now),
        2 => Ok(When::Beat),
        3 => Ok(When::Bar),
        _ => Err(ProtocolError::Value),
    }
}

/// One to [`CHUNK_EVENTS`] events in their original order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chunk {
    events: [Timed<PhraseEvent>; CHUNK_EVENTS],
    len: usize,
}

impl Chunk {
    /// Copy one contiguous slice of a compiled phrase.
    ///
    /// # Errors
    /// Rejects an empty or oversized slice.
    pub fn new(events: &[Timed<PhraseEvent>]) -> Result<Self, ProtocolError> {
        let mut chunk = Self {
            events: [*events.first().ok_or(ProtocolError::Value)?; CHUNK_EVENTS],
            len: events.len(),
        };
        chunk
            .events
            .get_mut(..events.len())
            .ok_or(ProtocolError::Capacity)?
            .copy_from_slice(events);
        Ok(chunk)
    }

    /// Read the events in transmission order.
    #[must_use]
    pub fn as_slice(&self) -> &[Timed<PhraseEvent>] {
        &self.events[..self.len]
    }
}

/// A request on a v2 live loop endpoint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    /// Start a new upload. Its ID is this request's correlation ID.
    Begin {
        /// Destination at the time of submission.
        target: Target,
        /// Boundary to resolve when the complete part reaches the renderer.
        when: When,
        /// Positive cycle length, including the final rest.
        length: BeatDuration,
        /// Total number of actions expected before commit.
        count: u16,
    },
    /// Append whole events at the next expected offset.
    Chunk {
        /// Request ID of the matching begin.
        upload: u32,
        /// Zero-based event offset in the upload.
        offset: u16,
        /// Actions in playback order.
        events: Chunk,
    },
    /// Submit the complete part with this upload ID for validation and launch.
    Commit {
        /// Request ID of the matching begin.
        upload: u32,
    },
    /// Stop one loop at a boundary.
    Stop(Target, When),
    /// Cancel an uncommitted change to one loop.
    Cancel(Target),
    /// Inspect the active and pending revisions.
    Status(Target),
}

impl Request {
    /// Target supplied in this record. Continuations inherit the upload's target.
    #[must_use]
    pub fn target(&self) -> Option<Target> {
        match *self {
            Self::Begin { target, .. }
            | Self::Stop(target, _)
            | Self::Cancel(target)
            | Self::Status(target) => Some(target),
            Self::Chunk { .. } | Self::Commit { .. } => None,
        }
    }
}

/// One terminal response, correlated with the request for this record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply {
    /// The host accepted a begin, chunk, stop, or cancellation request.
    Queued,
    /// Nonzero revision assigned to a submitted launch. It can still be pending.
    Launched(u64),
    /// Applied state at the host.
    Status(Status),
    /// The operation failed.
    Error(Error),
}

impl Writer<'_> {
    fn event(&mut self, event: Timed<PhraseEvent>) -> Result<(), ProtocolError> {
        self.bytes(&event.at.numerator().to_le_bytes())?;
        self.bytes(&event.at.denominator().to_le_bytes())?;
        match event.value {
            PhraseEvent::Midi(MidiMessage::Control(120.., _)) => Err(ProtocolError::Value),
            PhraseEvent::Midi(message) => {
                self.bytes(&message.encode(0).ok_or(ProtocolError::Value)?)
            }
            PhraseEvent::Slide(note) => {
                let [_, key, velocity] = MidiMessage::On(note)
                    .encode(0)
                    .ok_or(ProtocolError::Value)?;
                self.bytes(&[1, key, velocity])
            }
            PhraseEvent::Set { parameter, value } if value.is_finite() => {
                self.byte(2)?;
                self.bytes(&parameter.to_le_bytes())?;
                self.bytes(&value.to_le_bytes())
            }
            PhraseEvent::Set { .. } => Err(ProtocolError::Value),
        }
    }
}

impl Reader<'_> {
    fn duration(&mut self) -> Result<BeatDuration, ProtocolError> {
        BeatDuration::new(
            u32::from_le_bytes(self.array()?),
            u32::from_le_bytes(self.array()?),
        )
        .ok_or(ProtocolError::Value)
    }

    fn event(&mut self) -> Result<Timed<PhraseEvent>, ProtocolError> {
        let at = Beat::from(self.duration()?);
        let value = match self.byte()? {
            1 => {
                let note = Note {
                    number: self.byte()?,
                    velocity: self.byte()?,
                };
                MidiMessage::On(note)
                    .encode(0)
                    .ok_or(ProtocolError::Value)?;
                PhraseEvent::Slide(note)
            }
            2 => {
                let parameter = u16::from_le_bytes(self.array()?);
                let value = f32::from_le_bytes(self.array()?);
                if !value.is_finite() {
                    return Err(ProtocolError::Value);
                }
                PhraseEvent::Set { parameter, value }
            }
            status => {
                let bytes = [status, self.byte()?, self.byte()?];
                let message = MidiMessage::decode(bytes).ok_or(ProtocolError::Value)?;
                if message.encode(0) != Some(bytes)
                    || matches!(message, MidiMessage::Control(120.., _))
                {
                    return Err(ProtocolError::Value);
                }
                PhraseEvent::Midi(message)
            }
        };
        Ok(Timed::new(at, value))
    }

    fn chunk(&mut self) -> Result<Chunk, ProtocolError> {
        let mut events = [self.event()?; CHUNK_EVENTS];
        let mut len = 1_usize;
        for slot in events.iter_mut().skip(1) {
            if self.0.is_empty() {
                break;
            }
            *slot = self.event()?;
            len = len.saturating_add(1);
        }
        Ok(Chunk { events, len })
    }
}

fn check_begin(length: BeatDuration, count: u16) -> Result<(), ProtocolError> {
    if length == BeatDuration::ZERO || usize::from(count) > MAX_EVENTS {
        return Err(ProtocolError::Value);
    }
    Ok(())
}

/// Encode one live loop request into a v2 SysEx frame.
///
/// # Errors
/// Rejects invalid fields and insufficient output space.
pub fn encode_request(id: u32, request: Request, out: &mut [u8]) -> Result<usize, ProtocolError> {
    let mut payload = [0; MAX_PAYLOAD];
    let mut w = Writer::new(&mut payload);
    let tag = match request {
        Request::Begin {
            target,
            when,
            length,
            count,
        } => {
            check_begin(length, count)?;
            w.target(target)?;
            w.byte(boundary(when))?;
            w.bytes(&length.numerator().to_le_bytes())?;
            w.bytes(&length.denominator().to_le_bytes())?;
            w.bytes(&count.to_le_bytes())?;
            40
        }
        Request::Chunk {
            upload,
            offset,
            events,
        } => {
            w.bytes(&upload.to_le_bytes())?;
            w.bytes(&offset.to_le_bytes())?;
            for event in events.as_slice() {
                w.event(*event)?;
            }
            41
        }
        Request::Commit { upload } => {
            w.bytes(&upload.to_le_bytes())?;
            42
        }
        Request::Stop(target, when) => {
            w.target(target)?;
            w.byte(boundary(when))?;
            43
        }
        Request::Cancel(target) => {
            w.target(target)?;
            44
        }
        Request::Status(target) => {
            w.target(target)?;
            45
        }
    };
    let len = w.len;
    protocol::encode_version(VERSION, id, tag, &payload[..len], out)
}

/// Decode a v2 live loop request into bounded storage.
///
/// # Errors
/// Rejects malformed envelopes, partial events, invalid fields, and trailing data.
pub fn decode_request(bytes: &[u8], scratch: &mut [u8]) -> Result<(u32, Request), ProtocolError> {
    let (id, tag, data) = protocol::decode_version(VERSION, bytes, scratch)?;
    let mut r = Reader(data);
    let msg = match tag {
        40 => {
            let target = r.target()?;
            let when = decode_boundary(r.byte()?)?;
            let length = r.duration()?;
            let count = u16::from_le_bytes(r.array()?);
            check_begin(length, count)?;
            Request::Begin {
                target,
                when,
                length,
                count,
            }
        }
        41 => Request::Chunk {
            upload: u32::from_le_bytes(r.array()?),
            offset: u16::from_le_bytes(r.array()?),
            events: r.chunk()?,
        },
        42 => Request::Commit {
            upload: u32::from_le_bytes(r.array()?),
        },
        43 => Request::Stop(r.target()?, decode_boundary(r.byte()?)?),
        44 => Request::Cancel(r.target()?),
        45 => Request::Status(r.target()?),
        _ => return Err(ProtocolError::Frame),
    };
    r.finish()?;
    Ok((id, msg))
}

/// Encode a live loop response. Zero represents an absent revision on the wire.
///
/// # Errors
/// Rejects a present revision of zero or insufficient output space.
pub fn encode_reply(id: u32, reply: Reply, out: &mut [u8]) -> Result<usize, ProtocolError> {
    let mut payload = [0; 17];
    let mut w = Writer::new(&mut payload);
    let tag = match reply {
        Reply::Queued => return super::encode_reply(id, super::Reply::Queued, out),
        Reply::Error(error) => return super::encode_reply(id, super::Reply::Error(error), out),
        Reply::Launched(0) => return Err(ProtocolError::Value),
        Reply::Launched(revision) => {
            w.bytes(&revision.to_le_bytes())?;
            79
        }
        Reply::Status(Status { active, pending }) => {
            if active == Some(0) || matches!(pending, Some((_, Some(0)))) {
                return Err(ProtocolError::Value);
            }
            w.bytes(&active.unwrap_or(0).to_le_bytes())?;
            if let Some((when, next)) = pending {
                w.byte(boundary(when))?;
                w.bytes(&next.unwrap_or(0).to_le_bytes())?;
            } else {
                w.byte(0)?;
            }
            80
        }
    };
    let len = w.len;
    protocol::encode_version(VERSION, id, tag, &payload[..len], out)
}

/// Decode a correlated live loop response.
///
/// # Errors
/// Rejects unrelated records, malformed envelopes, and invalid fields.
pub fn decode_reply(bytes: &[u8], scratch: &mut [u8]) -> Result<(u32, Reply), ProtocolError> {
    if matches!(bytes.get(5), Some(75 | 77)) {
        let (id, reply) = super::decode_reply(bytes, scratch)?;
        return Ok((
            id,
            match reply {
                super::Reply::Queued => Reply::Queued,
                super::Reply::Error(error) => Reply::Error(error),
                _ => return Err(ProtocolError::Frame),
            },
        ));
    }
    let (id, tag, data) = protocol::decode_version(VERSION, bytes, scratch)?;
    let mut r = Reader(data);
    let reply = match tag {
        79 => {
            let revision = u64::from_le_bytes(r.array()?);
            if revision == 0 {
                return Err(ProtocolError::Value);
            }
            Reply::Launched(revision)
        }
        80 => {
            let active = u64::from_le_bytes(r.array()?);
            let pending = match r.byte()? {
                0 => None,
                code => {
                    let when = decode_boundary(code)?;
                    let next = u64::from_le_bytes(r.array()?);
                    Some((when, (next != 0).then_some(next)))
                }
            };
            Reply::Status(Status {
                active: (active != 0).then_some(active),
                pending,
            })
        }
        _ => return Err(ProtocolError::Frame),
    };
    r.finish()?;
    Ok((id, reply))
}
