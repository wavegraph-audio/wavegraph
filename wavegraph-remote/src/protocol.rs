//! Shared MIDI SysEx framing, v1 graph discovery, and host shutdown.
//!
//! A query receives `Begin`, node records, contiguous bytecode chunks, then `End`.
//! Every reply echoes the request ID. A complete snapshot belongs to one revision.
//! Each record is its own SysEx message so ordinary MIDI can run between records.
//! The development namespace is `F0 7D 57 47`, followed by version, message kind,
//! five little-endian seven-bit request-ID digits, packed payload, and `F7`.
//! Payload groups contain a high-bit mask followed by up to seven low-bit bytes.
//! This protocol does not serialize Rust memory layouts or private message enums.
//! An optional desktop shutdown request uses kind 7 with an empty payload.

use core::{fmt, str};

/// Maximum decoded payload size for one record.
pub const MAX_PAYLOAD: usize = 80;
/// Storage sufficient for any encoded record, including its MIDI framing.
pub const MAX_FRAME: usize = 112;
/// Legacy snapshot, bank, media, and shutdown protocol version.
pub const VERSION: u8 = 1;
const PREFIX: [u8; 4] = [0xf0, 0x7d, b'W', b'G'];
const HEADER: usize = 11;
const SHUTDOWN: u8 = 7;

/// Why a received record or an encoding request was invalid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProtocolError {
    /// Malformed MIDI framing, packing, message length, or message kind.
    Frame,
    /// The peer uses a different protocol version.
    Version,
    /// The record exceeds a bounded buffer.
    Capacity,
    /// A field contains an invalid value.
    Value,
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Frame => "malformed WaveGraph remote record",
            Self::Version => "unsupported WaveGraph remote protocol version",
            Self::Capacity => "WaveGraph remote record exceeds its capacity",
            Self::Value => "invalid WaveGraph remote field",
        })
    }
}

impl core::error::Error for ProtocolError {}

/// Target-side failure for a graph query.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorCode {
    /// The endpoint is already sending another snapshot; retry later.
    Busy,
    /// No audio block has been accepted yet.
    NotReady,
    /// This operation is not supported.
    Unsupported,
}

/// Metadata captured together with the applied graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SnapshotMeta {
    /// Connection epoch supplied by the endpoint; not a persistent device UUID.
    pub session: u32,
    /// Topology revision within the running engine session.
    pub revision: u32,
    /// First frame of an accepted block using this captured configuration.
    pub first_frame: u64,
    /// Number of node records that follow.
    pub nodes: u8,
    /// Total number of signal bytecode bytes that follow.
    pub code_len: u16,
}

/// Borrowed description of one native process instance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NodeRef<'a> {
    /// Object-table ID used by this snapshot's signal bytecode.
    pub id: u8,
    /// Assignment generation; replacing an instrument changes this value.
    pub generation: u32,
    /// Unique ASCII identifier starting with a letter. Instance queries also allow underscores.
    pub alias: &'a str,
    /// Printable ASCII type name, for example `wavegraph-303`.
    pub kind: &'a str,
    /// Zero-based MIDI input channel, or none for an unbound process.
    pub midi_channel: Option<u8>,
    /// Local inlet kinds in order: zero for signal, one for message.
    pub inlets: &'a [u8],
    /// Local outlet kinds in order: zero for signal, one for message.
    pub outlets: &'a [u8],
}

/// One query or response record. No variant owns or allocates storage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message<'a> {
    /// Request a coherent snapshot of the currently applied graph.
    Query,
    /// Start a snapshot and identify the signal buses bound to physical outputs.
    Begin {
        /// Captured revision, timeline, and record counts.
        meta: SnapshotMeta,
        /// Signal bus IDs, in physical-output order.
        outputs: &'a [u8],
    },
    /// Describe one of the native process objects in the snapshot.
    Node(NodeRef<'a>),
    /// Append contiguous signal bytecode to the snapshot.
    Code {
        /// Byte offset of this chunk in the complete program.
        offset: u16,
        /// Program bytes, including the bytecode version in the first chunk.
        bytes: &'a [u8],
    },
    /// Finish the snapshot. The client validates all counts and connections.
    End,
    /// Reject a query without changing the running graph.
    Error(ErrorCode),
}

/// Whether a complete or partial message starts with the remote namespace.
#[must_use]
pub fn is_remote(bytes: &[u8]) -> bool {
    bytes.starts_with(&PREFIX)
}

/// Read the correlation ID from a framed message without decoding its payload.
///
/// This envelope is shared across protocol versions. Clients can discard a
/// different request's reply before interpreting its version or payload.
///
/// # Errors
/// Rejects incomplete framing, a different namespace, or invalid request digits.
pub fn request_id(bytes: &[u8]) -> Result<u32, ProtocolError> {
    if bytes.len() < HEADER + 1 || !is_remote(bytes) || bytes.last() != Some(&0xf7) {
        return Err(ProtocolError::Frame);
    }
    if bytes[6..HEADER].iter().any(|digit| *digit >= 128) || bytes[10] > 15 {
        return Err(ProtocolError::Value);
    }
    let mut request = 0;
    for (digit, shift) in bytes[6..HEADER].iter().zip([0, 7, 14, 21, 28]) {
        request |= u32::from(*digit) << shift;
    }
    Ok(request)
}

fn header(version: u8, request: u32, kind: u8) -> [u8; HEADER] {
    let mut bytes = [0; HEADER];
    bytes[..4].copy_from_slice(&PREFIX);
    bytes[4] = version;
    bytes[5] = kind;
    for (digit, shift) in bytes[6..].iter_mut().zip([0, 7, 14, 21, 28]) {
        *digit = (request >> shift).to_le_bytes()[0] & 0x7f;
    }
    bytes
}

/// Encode a desktop engine shutdown request as one complete MIDI SysEx message.
/// The host closes the stream during shutdown. MIDI Stop only stops its transport.
#[must_use]
pub fn shutdown(request: u32) -> [u8; HEADER + 1] {
    let mut bytes = [0; HEADER + 1];
    bytes[..HEADER].copy_from_slice(&header(VERSION, request, SHUTDOWN));
    bytes[HEADER] = 0xf7;
    bytes
}

/// Recognize the complete, payload-free v1 shutdown request.
#[must_use]
pub fn is_shutdown(bytes: &[u8]) -> bool {
    bytes.len() == HEADER + 1
        && bytes[4] == VERSION
        && bytes[5] == SHUTDOWN
        && request_id(bytes).is_ok()
}

/// Classify incoming graph requests on a device that only serves snapshots.
/// Returns the correlation ID and whether the record is a query. Well-framed
/// graph replies are unsupported requests in this direction.
#[must_use]
pub fn graph_request(bytes: &[u8]) -> Option<(u32, bool)> {
    let id = request_id(bytes).ok()?;
    if bytes[4] != VERSION || bytes.len() > MAX_FRAME {
        return None;
    }
    match bytes[5] {
        1 if bytes.len() == HEADER + 1 => Some((id, true)),
        2..=6 => Some((id, false)),
        _ => None,
    }
}

/// The two snapshot requests and records sent in the wrong direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GraphRequest {
    /// Original query. Return aliases accepted by the original v1 decoder.
    Aliases,
    /// Opt in to instrument instance names and underscore-containing aliases.
    Instances,
    /// A graph response sent to an endpoint as a request.
    Unsupported,
}

/// Request a snapshot with instance names. An empty Begin record is reserved
/// for this client-to-endpoint operation. Original v1 endpoints explicitly
/// reply Unsupported to this record, allowing a fallback without a timeout.
#[must_use]
pub fn query_instances(request: u32) -> [u8; HEADER + 1] {
    let mut frame = [0; HEADER + 1];
    frame[..HEADER].copy_from_slice(&header(VERSION, request, 2));
    frame[HEADER] = 0xf7;
    frame
}

/// Classify both snapshot queries using the validated v1 request envelope.
#[must_use]
pub fn snapshot_request(bytes: &[u8]) -> Option<(u32, GraphRequest)> {
    let (id, query) = graph_request(bytes)?;
    let request = if query {
        GraphRequest::Aliases
    } else if bytes[5] == 2 && bytes.len() == HEADER + 1 {
        GraphRequest::Instances
    } else {
        GraphRequest::Unsupported
    };
    Some((id, request))
}

/// Encode one complete SysEx record into caller-owned storage.
///
/// # Errors
/// Returns an error for invalid fields or insufficient output capacity.
pub fn encode(
    request: u32,
    message: Message<'_>,
    output: &mut [u8],
) -> Result<usize, ProtocolError> {
    let mut payload = [0; MAX_PAYLOAD];
    let mut writer = Writer::new(&mut payload);
    let kind = match message {
        Message::Query => 1,
        Message::Begin { meta, outputs } => {
            writer.bytes(&meta.session.to_le_bytes())?;
            writer.bytes(&meta.revision.to_le_bytes())?;
            writer.bytes(&meta.first_frame.to_le_bytes())?;
            writer.byte(meta.nodes)?;
            writer.bytes(&meta.code_len.to_le_bytes())?;
            writer.byte(length(outputs)?)?;
            writer.bytes(outputs)?;
            2
        }
        Message::Node(node) => {
            validate_node(node)?;
            writer.byte(node.id)?;
            writer.bytes(&node.generation.to_le_bytes())?;
            writer.byte(node.midi_channel.unwrap_or(255))?;
            writer.byte(length(node.inlets)?)?;
            writer.byte(length(node.outlets)?)?;
            writer.byte(length(node.alias.as_bytes())?)?;
            writer.byte(length(node.kind.as_bytes())?)?;
            writer.bytes(node.inlets)?;
            writer.bytes(node.outlets)?;
            writer.bytes(node.alias.as_bytes())?;
            writer.bytes(node.kind.as_bytes())?;
            3
        }
        Message::Code { offset, bytes } => {
            if bytes.is_empty() {
                return Err(ProtocolError::Value);
            }
            writer.bytes(&offset.to_le_bytes())?;
            writer.bytes(bytes)?;
            4
        }
        Message::End => 5,
        Message::Error(code) => {
            writer.byte(match code {
                ErrorCode::Busy => 1,
                ErrorCode::NotReady => 2,
                ErrorCode::Unsupported => 3,
            })?;
            6
        }
    };
    let payload_len = writer.len;
    encode_record(request, kind, &payload[..payload_len], output)
}

pub(crate) fn encode_record(
    request: u32,
    kind: u8,
    payload: &[u8],
    output: &mut [u8],
) -> Result<usize, ProtocolError> {
    encode_version(VERSION, request, kind, payload, output)
}

pub(crate) fn encode_version(
    version: u8,
    request: u32,
    kind: u8,
    payload: &[u8],
    output: &mut [u8],
) -> Result<usize, ProtocolError> {
    if payload.len() > MAX_PAYLOAD {
        return Err(ProtocolError::Capacity);
    }
    let mut writer = Writer::new(output);
    writer.bytes(&header(version, request, kind))?;
    for chunk in payload.chunks(7) {
        let mask = chunk
            .iter()
            .enumerate()
            .fold(0u8, |mask, (bit, byte)| mask | ((byte >> 7) << bit));
        writer.byte(mask)?;
        for byte in chunk {
            writer.byte(byte & 0x7f)?;
        }
    }
    writer.byte(0xf7)?;
    Ok(writer.len)
}

/// Decode one complete SysEx record into the supplied payload buffer.
///
/// Returned strings and slices borrow `scratch`, which must remain unchanged
/// while the returned message is used. A record is never partially accepted.
///
/// # Errors
/// Rejects malformed, noncanonical, oversized, and unsupported records.
pub fn decode<'a>(
    bytes: &[u8],
    scratch: &'a mut [u8],
) -> Result<(u32, Message<'a>), ProtocolError> {
    let (request, kind, payload) = decode_record(bytes, scratch)?;
    let mut reader = Reader(payload);
    decode_message(request, kind, &mut reader)
}

pub(crate) fn decode_record<'a>(
    bytes: &[u8],
    scratch: &'a mut [u8],
) -> Result<(u32, u8, &'a [u8]), ProtocolError> {
    decode_version(VERSION, bytes, scratch)
}

pub(crate) fn decode_version<'a>(
    version: u8,
    bytes: &[u8],
    scratch: &'a mut [u8],
) -> Result<(u32, u8, &'a [u8]), ProtocolError> {
    let request = request_id(bytes)?;
    if bytes.len() > MAX_FRAME {
        return Err(ProtocolError::Frame);
    }
    let body = bytes.strip_suffix(&[0xf7]).ok_or(ProtocolError::Frame)?;
    if body[1..].iter().any(|b| *b >= 128) {
        return Err(ProtocolError::Frame);
    }
    if bytes[4] != version {
        return Err(ProtocolError::Version);
    }
    let mut writer = Writer::new(scratch);
    for chunk in body[HEADER..].chunks(8) {
        let (&mask, data) = chunk.split_first().ok_or(ProtocolError::Frame)?;
        if data.is_empty() || (mask >> data.len()) != 0 {
            return Err(ProtocolError::Frame);
        }
        for (bit, byte) in data.iter().enumerate() {
            writer.byte(byte | (((mask >> bit) & 1) << 7))?;
        }
    }
    let len = writer.len;
    if len > MAX_PAYLOAD {
        return Err(ProtocolError::Capacity);
    }
    Ok((request, bytes[5], &scratch[..len]))
}

fn decode_message<'a>(
    request: u32,
    kind: u8,
    reader: &mut Reader<'a>,
) -> Result<(u32, Message<'a>), ProtocolError> {
    let message = match kind {
        1 => Message::Query,
        2 => {
            let meta = SnapshotMeta {
                session: u32::from_le_bytes(reader.array()?),
                revision: u32::from_le_bytes(reader.array()?),
                first_frame: u64::from_le_bytes(reader.array()?),
                nodes: reader.byte()?,
                code_len: u16::from_le_bytes(reader.array()?),
            };
            let count = reader.byte()?;
            Message::Begin {
                meta,
                outputs: reader.take(usize::from(count))?,
            }
        }
        3 => {
            let id = reader.byte()?;
            let generation = u32::from_le_bytes(reader.array()?);
            let channel = reader.byte()?;
            let inputs = reader.byte()?;
            let outputs = reader.byte()?;
            let alias_len = reader.byte()?;
            let kind_len = reader.byte()?;
            let node = NodeRef {
                id,
                generation,
                midi_channel: (channel != 255).then_some(channel),
                inlets: reader.take(usize::from(inputs))?,
                outlets: reader.take(usize::from(outputs))?,
                alias: str::from_utf8(reader.take(usize::from(alias_len))?)
                    .map_err(|_| ProtocolError::Value)?,
                kind: str::from_utf8(reader.take(usize::from(kind_len))?)
                    .map_err(|_| ProtocolError::Value)?,
            };
            validate_node(node)?;
            Message::Node(node)
        }
        4 => {
            let offset = u16::from_le_bytes(reader.array()?);
            let bytes = reader.take(reader.0.len())?;
            if bytes.is_empty() {
                return Err(ProtocolError::Value);
            }
            Message::Code { offset, bytes }
        }
        5 => Message::End,
        6 => Message::Error(match reader.byte()? {
            1 => ErrorCode::Busy,
            2 => ErrorCode::NotReady,
            3 => ErrorCode::Unsupported,
            _ => return Err(ProtocolError::Value),
        }),
        _ => return Err(ProtocolError::Frame),
    };
    if !reader.0.is_empty() {
        return Err(ProtocolError::Frame);
    }
    Ok((request, message))
}

fn validate_node(node: NodeRef<'_>) -> Result<(), ProtocolError> {
    if node.alias.is_empty()
        || node.alias.len() > 32
        || !node
            .alias
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
        || !node
            .alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || node.kind.is_empty()
        || node.kind.len() > 32
        || !node.kind.bytes().all(|b| (0x20..=0x7e).contains(&b))
        || node.midi_channel.is_some_and(|channel| channel >= 16)
        || node.inlets.iter().chain(node.outlets).any(|kind| *kind > 1)
    {
        return Err(ProtocolError::Value);
    }
    Ok(())
}

fn length(bytes: &[u8]) -> Result<u8, ProtocolError> {
    u8::try_from(bytes.len()).map_err(|_| ProtocolError::Capacity)
}

pub(crate) struct Writer<'a> {
    bytes: &'a mut [u8],
    pub(crate) len: usize,
}

impl<'a> Writer<'a> {
    pub(crate) fn new(bytes: &'a mut [u8]) -> Self {
        Self { bytes, len: 0 }
    }
    pub(crate) fn byte(&mut self, byte: u8) -> Result<(), ProtocolError> {
        self.bytes(&[byte])
    }
    pub(crate) fn bytes(&mut self, bytes: &[u8]) -> Result<(), ProtocolError> {
        let end = self
            .len
            .checked_add(bytes.len())
            .ok_or(ProtocolError::Capacity)?;
        self.bytes
            .get_mut(self.len..end)
            .ok_or(ProtocolError::Capacity)?
            .copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }
}

pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);

impl<'a> Reader<'a> {
    pub(crate) fn byte(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.array::<1>()?[0])
    }
    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], ProtocolError> {
        self.take(N)?.try_into().map_err(|_| ProtocolError::Frame)
    }
    pub(crate) fn take(&mut self, len: usize) -> Result<&'a [u8], ProtocolError> {
        let (value, rest) = self.0.split_at_checked(len).ok_or(ProtocolError::Frame)?;
        self.0 = rest;
        Ok(value)
    }
}
