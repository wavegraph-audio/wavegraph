//! Remote v2 discovery and native parameter operations over MIDI SysEx.
//!
//! Each record uses the common [envelope](crate::protocol) with version 2.
//! Tags 32 through 39 are requests and 64 through 78 are replies. The optional
//! live loop extension uses requests 40 through 45 and replies 79 and 80. This
//! keeps them distinct from v1 bank and media records on shared dispatchers.
//! Multibyte fields use little-endian byte order before MIDI packing. Floats
//! are finite IEEE 754 binary32 values. Strings are UTF-8 without controls.
//! A field at the end of a record consumes the remaining bytes, including
//! the optional port name (absent if empty). Within a parameter record,
//! each string has a one-byte length prefix. The record ends with the
//! integer flag, operation mask, choice count, and controller bytes.
//!
//! A graph begins with [`Reply::Begin`]. Each [`Reply::Node`] has one
//! [`Reply::Alias`] followed by its ordered inlets and then outlets. Contiguous
//! bytecode chunks follow the last port. Descriptions and MIDI explanations
//! start with [`Reply::Count`]. Each parameter in a description is followed
//! by its choices, in ascending order. Graph, description, and MIDI
//! explanation streams finish with [`Reply::End`]. An error terminates any
//! exchange. Consumers must discard a partial stream on error or timeout.

use crate::protocol::{self, MAX_PAYLOAD, ProtocolError, Reader, Writer};
use core::str;
use wavegraph_core::{
    InstrumentId,
    parameter::{ParameterOwner, State},
};

#[cfg(feature = "live")]
pub mod live;

/// Discovery version, independent of signal bytecode and the crate version.
pub const VERSION: u8 = 2;
/// Can read applied values in native units.
pub const READ: u8 = 1;
/// Can request a native edit.
pub const WRITE: u8 = 2;
/// Can conditionally read the latest state after a frame.
pub const WATCH: u8 = 4;
/// The host also accepts bounded long polls on parameters marked [`WATCH`].
pub const WAIT: u8 = 8;
const PARAMETER_OPERATIONS: u8 = READ | WRITE | WATCH;
/// The full v2 Hello mask. Individual parameters advertise only read, write,
/// and watch. The host negotiates long polling once for the whole connection.
pub const ALL_OPERATIONS: u8 = PARAMETER_OPERATIONS | WAIT;
/// Maximum time a host can hold a single [`Request::Wait`], in milliseconds.
pub const MAX_WAIT_MS: u16 = 500;

/// Last accepted state and time budget for one [`Request::Wait`] (tag 39).
///
/// [`Request::Watch`] carries a frame number. Despite its name, this struct
/// belongs to **Wait**. The client sends the state it last saw so the host
/// can [compare it](crate::discovery::observe) on the very first block,
/// even if the knob moved between requests. The host can forget the client's
/// observation as soon as it replies.
///
/// # Why keep the frame number on the client?
///
/// A [`Target`] takes 13 bytes (three `u32` fields and a node byte). Add a
/// two-byte parameter ID, two four-byte values, one owner byte, and a
/// two-byte hold time in milliseconds. That gives 26 bytes before packing.
/// The [SysEx envelope](crate::protocol) adds a mask for each group of up
/// to seven bytes, an 11-byte header, and one terminator. The result is
/// `26 + 4 + 11 + 1 = 42` bytes.
///
/// USB MIDI carries three SysEx bytes per four-byte event. Those 42 bytes
/// fill 14 events, or 56 bytes of the FM-1's 64-byte transfer. Adding the
/// eight-byte frame would take the packed message to 51 bytes, or 17 events
/// (68 bytes). Instead, the client checks the frame in [`Reply::Value`]
/// against its local copy before accepting a change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Watch {
    /// A change to any of the three fields wakes the caller.
    pub state: State,
    /// Maximum hold time in milliseconds, from 1 through [`MAX_WAIT_MS`].
    pub wait_ms: u16,
}

/// Runtime binding from one applied graph. Check all four fields before use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Target {
    /// Connection epoch.
    pub session: u32,
    /// Applied topology revision.
    pub revision: u32,
    /// Native object-table index in the signal program.
    pub node: u8,
    /// Assignment generation of the slot.
    pub generation: u32,
}

/// A command on the v2 discovery endpoint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    /// Discover supported operations.
    Hello,
    /// Fetch one applied graph snapshot.
    Graph,
    /// Fetch the parameter definition for this assignment.
    Describe(Target),
    /// Read a parameter by ID.
    Get(Target, u16),
    /// Submit an edit by ID in native units.
    Set(Target, u16, f32),
    /// Read the latest parameter state if newer than the supplied frame.
    Watch(Target, u16, u64),
    /// Wait for a different applied state or return [`Reply::Unchanged`] at expiry.
    Wait(Target, u16, Watch),
    /// Explain a MIDI controller and value without applying either.
    Explain(Target, u8, u8),
}

/// A terminal rejection of a v2 request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Error {
    /// The responder cannot accept another operation yet.
    Busy = 1,
    /// There is no accepted block to report.
    NotReady = 2,
    /// The operation is unavailable for this endpoint or parameter.
    Unsupported = 3,
    /// Fetch a new graph before addressing this object again.
    Stale = 4,
    /// A field, parameter ID, or value is invalid.
    Invalid = 5,
}

/// One complete reply record. Variable-length fields borrow the decode buffer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reply<'a> {
    /// Negotiated protocol version is in the envelope.
    Hello {
        /// Supported operations, a mask of [`READ`], [`WRITE`], [`WATCH`], and [`WAIT`].
        operations: u8,
    },
    /// First record of a graph snapshot.
    Begin {
        /// Connection epoch.
        session: u32,
        /// Applied topology revision.
        revision: u32,
        /// First accepted frame using this revision.
        first_frame: u64,
        /// Up to 256 nodes with byte-sized IDs.
        nodes: u16,
        /// Exact byte count of the active signal program.
        code_len: u16,
        /// Physical outputs in bus order.
        outputs: &'a [u8],
    },
    /// One native object. Independent optional fields preserve distinct identities.
    Node {
        /// Snapshot-local object index.
        id: u8,
        /// Assignment generation within this connection.
        generation: u32,
        /// Zero-based MIDI channel.
        channel: Option<u8>,
        /// Nonzero instance serial, paired with the canonical kind.
        serial: Option<u32>,
        /// Nonzero musical track number.
        track: Option<u32>,
        /// Shared parameter definition ID local to the captured graph.
        definition: Option<u16>,
        /// Number of inlet records.
        inputs: u8,
        /// Number of outlet records.
        outputs: u8,
        /// Canonical kind when a serial is present. Up to 61 bytes with a
        /// definition ID or 63 bytes without one.
        kind: &'a str,
    },
    /// Scoped alias of at most 80 bytes, independent of instance identity.
    Alias(&'a str),
    /// One local port in process order, including message ports.
    Port {
        /// Signal when true, discrete messages otherwise.
        signal: bool,
        /// Public name of at most 79 bytes if available.
        name: Option<&'a str>,
    },
    /// Byte offset and a nonempty chunk of at most 78 bytes of signal bytecode.
    Code(u16, &'a [u8]),
    /// All records for this request have been sent.
    End,
    /// Number of parameter or mapping records to follow, excluding choices.
    Count(u16),
    /// Native parameter metadata. MIDI mappings may span several parameters.
    /// The key, label, unit, and controller bytes share 64 bytes in total.
    Parameter {
        /// Stable ID within this definition.
        id: u16,
        /// Stable machine-readable key.
        key: &'a str,
        /// Human-readable label.
        label: &'a str,
        /// Native unit or the empty string.
        unit: &'a str,
        /// Minimum accepted value.
        min: f32,
        /// Maximum accepted value.
        max: f32,
        /// Whether fractional values are excluded.
        integer: bool,
        /// Operations allowed by the parameter and this endpoint.
        operations: u8,
        /// Associated MIDI controllers, possibly empty.
        ccs: &'a [u8],
        /// Number of choice records that immediately follow.
        choices: u8,
    },
    /// One choice in a discrete parameter's domain.
    Choice(&'a str),
    /// Parameter ID and the native value a MIDI controller would request.
    Mapped(u16, f32),
    /// Applied parameter state, including automation ownership.
    Value {
        /// Accepted block's frame cursor.
        frame: u64,
        /// Base and sounding values in native units.
        state: State,
    },
    /// An edit entered the queue. It may still be pending at the renderer.
    Queued,
    /// No newer frame for Watch, or no state change before Wait expired.
    Unchanged,
    /// Request rejected or a stream aborted.
    Error(Error),
}

/// Check the namespace and version before dispatch. Decode before acting.
#[must_use]
pub fn is_v2(bytes: &[u8]) -> bool {
    protocol::is_remote(bytes) && bytes.get(4) == Some(&VERSION)
}

/// Recognize a v2 live loop request before decoding, even on a host that
/// cannot play loops. Such hosts can answer with [`Error::Unsupported`].
#[must_use]
pub fn is_live_request(bytes: &[u8]) -> bool {
    is_v2(bytes) && matches!(bytes.get(5), Some(40..=45))
}

impl Writer<'_> {
    fn state(&mut self, state: State) -> Result<(), ProtocolError> {
        self.bytes(&state.base.to_le_bytes())?;
        self.bytes(&state.effective.to_le_bytes())?;
        self.byte(match state.owner {
            ParameterOwner::Program => 0,
            ParameterOwner::Manual => 1,
            ParameterOwner::Clip => 2,
        })
    }

    fn target(&mut self, t: Target) -> Result<(), ProtocolError> {
        self.bytes(&t.session.to_le_bytes())?;
        self.bytes(&t.revision.to_le_bytes())?;
        self.byte(t.node)?;
        self.bytes(&t.generation.to_le_bytes())
    }

    fn counted(&mut self, data: &[u8]) -> Result<(), ProtocolError> {
        self.byte(u8::try_from(data.len()).map_err(|_| ProtocolError::Capacity)?)?;
        self.bytes(data)
    }
}

impl<'a> Reader<'a> {
    fn state(&mut self) -> Result<State, ProtocolError> {
        Ok(State {
            base: f32::from_le_bytes(self.array()?),
            effective: f32::from_le_bytes(self.array()?),
            owner: match self.byte()? {
                0 => ParameterOwner::Program,
                1 => ParameterOwner::Manual,
                2 => ParameterOwner::Clip,
                _ => return Err(ProtocolError::Value),
            },
        })
    }

    fn flag(&mut self) -> Result<bool, ProtocolError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ProtocolError::Value),
        }
    }

    fn target(&mut self) -> Result<Target, ProtocolError> {
        Ok(Target {
            session: u32::from_le_bytes(self.array()?),
            revision: u32::from_le_bytes(self.array()?),
            node: self.byte()?,
            generation: u32::from_le_bytes(self.array()?),
        })
    }

    fn nonzero(&mut self) -> Result<Option<u32>, ProtocolError> {
        let number = u32::from_le_bytes(self.array()?);
        Ok((number != 0).then_some(number))
    }

    fn string(&mut self) -> Result<&'a str, ProtocolError> {
        let n = self.byte()?;
        str::from_utf8(self.take(usize::from(n))?).map_err(|_| ProtocolError::Value)
    }

    fn rest(&mut self) -> Result<&'a [u8], ProtocolError> {
        self.take(self.0.len())
    }

    fn text(&mut self) -> Result<&'a str, ProtocolError> {
        str::from_utf8(self.rest()?).map_err(|_| ProtocolError::Value)
    }

    fn finish(self) -> Result<(), ProtocolError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ProtocolError::Frame)
        }
    }
}

fn validate_request(msg: Request) -> Result<(), ProtocolError> {
    match msg {
        Request::Wait(_, _, w)
            if !(1..=MAX_WAIT_MS).contains(&w.wait_ms)
                || !w.state.base.is_finite()
                || !w.state.effective.is_finite() =>
        {
            Err(ProtocolError::Value)
        }
        Request::Set(_, _, value) if !value.is_finite() => Err(ProtocolError::Value),
        Request::Explain(_, cc, value) if cc > 127 || value > 127 => Err(ProtocolError::Value),
        _ => Ok(()),
    }
}

/// Encode one complete request into a caller-owned frame.
///
/// # Errors
/// Rejects invalid fields or insufficient storage.
pub fn encode_request(request: u32, msg: Request, out: &mut [u8]) -> Result<usize, ProtocolError> {
    validate_request(msg)?;
    let mut payload = [0; MAX_PAYLOAD];
    let mut writer = Writer::new(&mut payload);
    let tag = match msg {
        Request::Hello => 32,
        Request::Graph => 33,
        Request::Describe(target) => {
            writer.target(target)?;
            34
        }
        Request::Get(target, id) => {
            writer.target(target)?;
            writer.bytes(&id.to_le_bytes())?;
            35
        }
        Request::Set(target, id, value) => {
            writer.target(target)?;
            writer.bytes(&id.to_le_bytes())?;
            writer.bytes(&value.to_le_bytes())?;
            36
        }
        Request::Watch(target, id, frame) => {
            writer.target(target)?;
            writer.bytes(&id.to_le_bytes())?;
            writer.bytes(&frame.to_le_bytes())?;
            37
        }
        Request::Explain(target, cc, value) => {
            writer.target(target)?;
            writer.bytes(&[cc, value])?;
            38
        }
        Request::Wait(target, id, watch) => {
            writer.target(target)?;
            writer.bytes(&id.to_le_bytes())?;
            writer.state(watch.state)?;
            writer.bytes(&watch.wait_ms.to_le_bytes())?;
            39
        }
    };
    let len = writer.len;
    protocol::encode_version(VERSION, request, tag, &payload[..len], out)
}

/// Decode one complete request.
///
/// # Errors
/// Rejects replies, other versions, malformed frames, or invalid fields.
pub fn decode_request(bytes: &[u8], scratch: &mut [u8]) -> Result<(u32, Request), ProtocolError> {
    let (id, tag, data) = protocol::decode_version(VERSION, bytes, scratch)?;
    let mut r = Reader(data);
    let msg = match tag {
        32 => Request::Hello,
        33 => Request::Graph,
        34 => Request::Describe(r.target()?),
        35 => Request::Get(r.target()?, u16::from_le_bytes(r.array()?)),
        36 => Request::Set(
            r.target()?,
            u16::from_le_bytes(r.array()?),
            f32::from_le_bytes(r.array()?),
        ),
        37 => Request::Watch(
            r.target()?,
            u16::from_le_bytes(r.array()?),
            u64::from_le_bytes(r.array()?),
        ),
        38 => Request::Explain(r.target()?, r.byte()?, r.byte()?),
        39 => Request::Wait(
            r.target()?,
            u16::from_le_bytes(r.array()?),
            Watch {
                state: r.state()?,
                wait_ms: u16::from_le_bytes(r.array()?),
            },
        ),
        _ => return Err(ProtocolError::Frame),
    };
    r.finish()?;
    validate_request(msg)?;
    Ok((id, msg))
}

pub(crate) fn valid_path(text: &str) -> bool {
    text.split('.').all(InstrumentId::valid_kind)
}

fn validate_reply(msg: Reply<'_>) -> Result<(), ProtocolError> {
    let visible = |s: &str| !s.is_empty() && !s.chars().any(char::is_control);
    let valid = match msg {
        Reply::Hello { operations } => {
            operations & !ALL_OPERATIONS == 0 && (operations & WAIT == 0 || operations & WATCH != 0)
        }
        Reply::Begin {
            nodes,
            code_len,
            outputs,
            ..
        } => nodes <= 256 && code_len != 0 && outputs.len() <= 16,
        Reply::Node {
            channel,
            serial,
            track,
            kind,
            ..
        } => {
            channel.is_none_or(|n| n < 16)
                && track != Some(0)
                && match serial {
                    Some(n) => n != 0 && InstrumentId::valid_kind(kind),
                    None => visible(kind),
                }
        }
        Reply::Alias(alias) => valid_path(alias),
        Reply::Port { name, .. } => name.is_none_or(valid_path),
        Reply::Code(_, chunk) => !chunk.is_empty(),
        Reply::Parameter {
            key,
            label,
            unit,
            min,
            max,
            integer,
            operations,
            ccs,
            choices,
            ..
        } => {
            valid_path(key)
                && visible(label)
                && (unit.is_empty() || visible(unit))
                && min.is_finite()
                && max.is_finite()
                && min <= max
                && (choices == 0
                    || (integer && min == 0. && max == f32::from(choices.saturating_sub(1))))
                && operations & !PARAMETER_OPERATIONS == 0
                && ccs
                    .iter()
                    .enumerate()
                    .all(|(i, cc)| *cc < 128 && !ccs[..i].contains(cc))
        }
        Reply::Choice(label) => visible(label),
        Reply::Mapped(_, value) => value.is_finite(),
        Reply::Value { state, .. } => state.base.is_finite() && state.effective.is_finite(),
        Reply::End | Reply::Count(_) | Reply::Queued | Reply::Unchanged | Reply::Error(_) => true,
    };
    if valid {
        Ok(())
    } else {
        Err(ProtocolError::Value)
    }
}

/// Encode one reply record into caller-owned storage.
///
/// # Errors
/// Rejects invalid fields, a payload over 80 bytes, or insufficient storage.
pub fn encode_reply(request: u32, msg: Reply<'_>, out: &mut [u8]) -> Result<usize, ProtocolError> {
    validate_reply(msg)?;
    let mut payload = [0; MAX_PAYLOAD];
    let mut writer = Writer::new(&mut payload);
    let tag = match msg {
        Reply::Hello { operations } => {
            writer.byte(operations)?;
            64
        }
        Reply::Begin {
            session,
            revision,
            first_frame,
            nodes,
            code_len,
            outputs,
        } => {
            writer.bytes(&session.to_le_bytes())?;
            writer.bytes(&revision.to_le_bytes())?;
            writer.bytes(&first_frame.to_le_bytes())?;
            writer.bytes(&nodes.to_le_bytes())?;
            writer.bytes(&code_len.to_le_bytes())?;
            writer.bytes(outputs)?;
            65
        }
        Reply::Node {
            id,
            generation,
            channel,
            serial,
            track,
            definition,
            inputs,
            outputs,
            kind,
        } => {
            writer.byte(id)?;
            writer.bytes(&generation.to_le_bytes())?;
            writer.byte(channel.unwrap_or(255))?;
            writer.bytes(&serial.unwrap_or(0).to_le_bytes())?;
            writer.bytes(&track.unwrap_or(0).to_le_bytes())?;
            writer.byte(u8::from(definition.is_some()))?;
            if let Some(definition) = definition {
                writer.bytes(&definition.to_le_bytes())?;
            }
            writer.bytes(&[inputs, outputs])?;
            writer.bytes(kind.as_bytes())?;
            66
        }
        Reply::Alias(alias) => {
            writer.bytes(alias.as_bytes())?;
            67
        }
        Reply::Port { signal, name } => {
            writer.byte(u8::from(signal))?;
            writer.bytes(name.unwrap_or_default().as_bytes())?;
            68
        }
        Reply::Code(offset, bytes) => {
            writer.bytes(&offset.to_le_bytes())?;
            writer.bytes(bytes)?;
            69
        }
        Reply::End => 70,
        Reply::Parameter {
            id,
            key,
            label,
            unit,
            min,
            max,
            integer,
            operations,
            ccs,
            choices,
        } => {
            writer.bytes(&id.to_le_bytes())?;
            writer.counted(key.as_bytes())?;
            writer.counted(label.as_bytes())?;
            writer.counted(unit.as_bytes())?;
            writer.bytes(&min.to_le_bytes())?;
            writer.bytes(&max.to_le_bytes())?;
            writer.bytes(&[u8::from(integer), operations, choices])?;
            writer.bytes(ccs)?;
            71
        }
        Reply::Choice(label) => {
            writer.bytes(label.as_bytes())?;
            72
        }
        Reply::Mapped(id, value) => {
            writer.bytes(&id.to_le_bytes())?;
            writer.bytes(&value.to_le_bytes())?;
            73
        }
        Reply::Value { frame, state } => {
            writer.bytes(&frame.to_le_bytes())?;
            writer.state(state)?;
            74
        }
        Reply::Queued => 75,
        Reply::Unchanged => 76,
        Reply::Error(error) => {
            writer.byte(error as u8)?;
            77
        }
        Reply::Count(n) => {
            writer.bytes(&n.to_le_bytes())?;
            78
        }
    };
    let len = writer.len;
    protocol::encode_version(VERSION, request, tag, &payload[..len], out)
}

/// Decode and validate one reply, borrowing strings and slices from `scratch`.
///
/// # Errors
/// Rejects requests, other versions, malformed frames, or invalid fields.
pub fn decode_reply<'a>(
    bytes: &[u8],
    scratch: &'a mut [u8],
) -> Result<(u32, Reply<'a>), ProtocolError> {
    let (request, tag, data) = protocol::decode_version(VERSION, bytes, scratch)?;
    let mut r = Reader(data);
    let msg = match tag {
        64 => Reply::Hello {
            operations: r.byte()?,
        },
        65 => Reply::Begin {
            session: u32::from_le_bytes(r.array()?),
            revision: u32::from_le_bytes(r.array()?),
            first_frame: u64::from_le_bytes(r.array()?),
            nodes: u16::from_le_bytes(r.array()?),
            code_len: u16::from_le_bytes(r.array()?),
            outputs: r.rest()?,
        },
        66 => Reply::Node {
            id: r.byte()?,
            generation: u32::from_le_bytes(r.array()?),
            channel: match r.byte()? {
                255 => None,
                ch => Some(ch),
            },
            serial: r.nonzero()?,
            track: r.nonzero()?,
            definition: if r.flag()? {
                Some(u16::from_le_bytes(r.array()?))
            } else {
                None
            },
            inputs: r.byte()?,
            outputs: r.byte()?,
            kind: r.text()?,
        },
        67 => Reply::Alias(r.text()?),
        68 => Reply::Port {
            signal: r.flag()?,
            name: if r.0.is_empty() {
                None
            } else {
                Some(r.text()?)
            },
        },
        69 => Reply::Code(u16::from_le_bytes(r.array()?), r.rest()?),
        70 => Reply::End,
        71 => Reply::Parameter {
            id: u16::from_le_bytes(r.array()?),
            key: r.string()?,
            label: r.string()?,
            unit: r.string()?,
            min: f32::from_le_bytes(r.array()?),
            max: f32::from_le_bytes(r.array()?),
            integer: r.flag()?,
            operations: r.byte()?,
            choices: r.byte()?,
            ccs: r.rest()?,
        },
        72 => Reply::Choice(r.text()?),
        73 => Reply::Mapped(
            u16::from_le_bytes(r.array()?),
            f32::from_le_bytes(r.array()?),
        ),
        74 => Reply::Value {
            frame: u64::from_le_bytes(r.array()?),
            state: r.state()?,
        },
        75 => Reply::Queued,
        76 => Reply::Unchanged,
        77 => Reply::Error(match r.byte()? {
            1 => Error::Busy,
            2 => Error::NotReady,
            3 => Error::Unsupported,
            4 => Error::Stale,
            5 => Error::Invalid,
            _ => return Err(ProtocolError::Value),
        }),
        78 => Reply::Count(u16::from_le_bytes(r.array()?)),
        _ => return Err(ProtocolError::Frame),
    };
    r.finish()?;
    validate_reply(msg)?;
    Ok((request, msg))
}
