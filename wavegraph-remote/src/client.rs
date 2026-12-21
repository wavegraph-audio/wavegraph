mod controls;
#[cfg(feature = "live")]
mod live;
pub use controls::{Observation, Parameter, Subscription};
mod media;
use crate::{
    Channel, Graph, MidiCommand, Node, PortKind,
    graph::invalid,
    protocol::{self, ErrorCode, Message},
};
use alloc::vec::Vec;
use core::{hash::BuildHasher as _, time::Duration};
use std::{collections::hash_map::RandomState, io, time::Instant};

/// Bidirectional transport carrying complete MIDI messages.
///
/// Implementations supply message boundaries and bounded receive waits. A local
/// socket implementation can length-prefix the same messages; an in-process
/// implementation can pass them directly. No terminal behavior is required.
pub trait Transport {
    /// Submit one complete MIDI message.
    ///
    /// # Errors
    /// Returns an I/O error if the message cannot be submitted.
    fn send(&mut self, message: &[u8]) -> io::Result<()>;

    /// Receive one complete message, waiting at most `timeout`.
    ///
    /// # Errors
    /// Returns `TimedOut` on expiry, or a transport error on failure/disconnect.
    fn receive(&mut self, timeout: Duration) -> io::Result<Vec<u8>>;
}

/// A transport-independent MIDI controller and graph-discovery client.
#[derive(Debug)]
pub struct Client<T> {
    transport: T,
    definitions: controls::Definitions,
    request: u32,
}

impl<T: Transport> Client<T> {
    /// Start a client with a randomized request-ID seed for reply correlation.
    /// Request IDs are not authentication credentials.
    #[must_use]
    pub fn new(transport: T) -> Self {
        let seed = RandomState::new().hash_one(Instant::now()) & u64::from(u32::MAX);
        Self {
            transport,
            definitions: controls::Definitions::default(),
            request: u32::try_from(seed).unwrap_or_default(),
        }
    }

    /// Return the owned transport.
    #[must_use]
    pub fn into_transport(self) -> T {
        self.transport
    }

    // Every exchange, including a fallback, needs its own correlation ID.
    fn next_request(&mut self) -> u32 {
        self.request = self.request.wrapping_add(1);
        self.request
    }

    /// Send an ordinary MIDI command, validating data bytes before transmission.
    ///
    /// This confirms transport submission only. It does not wait for audio
    /// application, and ordinary MIDI commands have no remote completion receipt.
    ///
    /// # Errors
    /// Returns an error for invalid MIDI values or a failed transport send.
    pub fn send(&mut self, command: MidiCommand) -> io::Result<()> {
        let mut bytes = [0; 3];
        let len = command.encode(&mut bytes)?;
        self.transport.send(&bytes[..len])
    }

    /// Ask a desktop host to shut down its audio, DSP and remote connections.
    /// Returns on submission. A host endpoint with shutdown enabled closes the
    /// connection. FM-1 firmware does not implement engine shutdown.
    ///
    /// # Errors
    /// Reports transport submission failures.
    pub fn request_shutdown(&mut self) -> io::Result<()> {
        let request = self.next_request();
        self.transport.send(&protocol::shutdown(request))
    }

    /// Query a v1 graph from older releases. Instance bindings and port names are unavailable.
    ///
    /// Unrelated MIDI and replies to other requests are ignored. Missing,
    /// duplicated, out-of-order and malformed records fail the whole query.
    /// Every call starts fresh; a failed snapshot never replaces a caller's graph.
    ///
    /// # Errors
    /// Returns `TimedOut` when no complete snapshot arrives (including firmware
    /// without this protocol), a target rejection, or invalid-data/transport errors.
    pub fn graph_v1(&mut self, timeout: Duration) -> io::Result<Graph> {
        let deadline = deadline(timeout)?;
        let request = self.next_request();
        self.transport.send(&protocol::query_instances(request))?;
        match self.read_graph(deadline) {
            Err(error) if error.kind() == io::ErrorKind::Unsupported => (),
            result => return result,
        }
        // Older endpoints reject the extension explicitly. Correlate the retry
        // separately and keep the deadline shared by both exchanges.
        let request = self.next_request();
        let mut frame = [0; protocol::MAX_FRAME];
        let length =
            protocol::encode(request, Message::Query, &mut frame).map_err(invalid_protocol)?;
        self.transport.send(&frame[..length])?;
        self.read_graph(deadline)
    }

    fn read_graph(&mut self, deadline: Instant) -> io::Result<Graph> {
        let mut scratch = [0; protocol::MAX_PAYLOAD];
        let mut snapshot: Option<Snapshot> = None;
        loop {
            let bytes = self.receive_reply(deadline)?;
            let (_, message) = protocol::decode(&bytes, &mut scratch).map_err(invalid_protocol)?;
            match message {
                Message::Begin { meta, outputs } => {
                    if snapshot.is_some()
                        || meta.code_len == 0
                        || meta.code_len > 4096
                        || outputs.len() > 16
                    {
                        return Err(invalid("invalid or duplicate graph snapshot header"));
                    }
                    snapshot = Some(Snapshot::new(
                        meta.session,
                        meta.revision,
                        meta.first_frame,
                        usize::from(meta.nodes),
                        meta.code_len,
                        outputs,
                    ));
                }
                Message::Node(node) => {
                    let snapshot = snapshot
                        .as_mut()
                        .ok_or_else(|| invalid("node arrived before snapshot header"))?;
                    if snapshot.graph.nodes.len() >= snapshot.node_count
                        || !snapshot.graph.program.is_empty()
                        || snapshot
                            .graph
                            .nodes
                            .iter()
                            .any(|old| old.id == node.id || old.alias == node.alias)
                    {
                        return Err(invalid("unexpected or duplicate graph node"));
                    }
                    let midi_channel = node
                        .midi_channel
                        .map(|channel| Channel::new(channel.saturating_add(1)))
                        .transpose()?;
                    let ports = |bytes: &[u8]| {
                        bytes
                            .iter()
                            .map(|kind| {
                                if *kind == 0 {
                                    PortKind::Signal.into()
                                } else {
                                    PortKind::Message.into()
                                }
                            })
                            .collect()
                    };
                    snapshot.graph.nodes.push(Node {
                        id: node.id,
                        generation: node.generation,
                        alias: node.alias.into(),
                        instance: None,
                        track: None,
                        definition: None,
                        kind: node.kind.into(),
                        midi_channel,
                        inlets: ports(node.inlets),
                        outlets: ports(node.outlets),
                    });
                }
                Message::Code { offset, bytes } => {
                    let snapshot = snapshot
                        .as_mut()
                        .ok_or_else(|| invalid("bytecode arrived before snapshot header"))?;
                    if !snapshot.accepts_code(offset, bytes) {
                        return Err(invalid(
                            "missing, reordered, or oversized graph bytecode chunk",
                        ));
                    }
                    snapshot.graph.program.extend_from_slice(bytes);
                }
                Message::End => {
                    return snapshot
                        .ok_or_else(|| invalid("snapshot ended before its header"))?
                        .finish();
                }
                Message::Error(code) => {
                    return Err(match code {
                        ErrorCode::Busy => io::Error::new(
                            io::ErrorKind::WouldBlock,
                            "WaveGraph is serving another graph query; retry",
                        ),
                        ErrorCode::NotReady => io::Error::new(
                            io::ErrorKind::WouldBlock,
                            "WaveGraph has not accepted an audio block yet",
                        ),
                        ErrorCode::Unsupported => io::Error::new(
                            io::ErrorKind::Unsupported,
                            "WaveGraph does not support this query",
                        ),
                    });
                }
                Message::Query => {
                    return Err(invalid("received a query instead of a graph response"));
                }
            }
        }
    }
}

// Both wire formats send all nodes before contiguous bytecode chunks.
// The v2 count can represent all 256 node IDs, unlike the v1 header.
struct Snapshot {
    node_count: usize,
    code_len: usize,
    graph: Graph,
}

impl Snapshot {
    fn new(
        session: u32,
        revision: u32,
        first_frame: u64,
        node_count: usize,
        code_len: u16,
        outputs: &[u8],
    ) -> Self {
        let code_len = usize::from(code_len);
        Self {
            node_count,
            code_len,
            graph: Graph {
                session,
                revision,
                first_frame,
                nodes: Vec::with_capacity(node_count),
                program: Vec::with_capacity(code_len),
                outputs: outputs.to_vec(),
            },
        }
    }

    fn accepts_code(&self, offset: u16, bytes: &[u8]) -> bool {
        self.graph.nodes.len() == self.node_count
            && usize::from(offset) == self.graph.program.len()
            && !bytes.is_empty()
            && self.graph.program.len().saturating_add(bytes.len()) <= self.code_len
    }

    fn finish(self) -> io::Result<Graph> {
        if self.graph.nodes.len() != self.node_count || self.graph.program.len() != self.code_len {
            return Err(invalid("incomplete graph snapshot"));
        }
        self.graph.connections()?;
        Ok(self.graph)
    }
}

fn invalid_protocol(error: protocol::ProtocolError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

fn timed_out() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "no complete WaveGraph reply within deadline",
    )
}

fn deadline(timeout: Duration) -> io::Result<Instant> {
    Instant::now()
        .checked_add(timeout)
        .filter(|_| !timeout.is_zero())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "timeout must be finite and nonzero",
            )
        })
}

impl<T: Transport> Client<T> {
    // The transport has one outstanding query at a time. Filter unrelated MIDI
    // ahead of version-specific decoding, sharing one deadline across records.
    fn receive_reply(&mut self, deadline: Instant) -> io::Result<Vec<u8>> {
        loop {
            let wait = deadline
                .checked_duration_since(Instant::now())
                .filter(|wait| !wait.is_zero())
                .ok_or_else(timed_out)?;
            let bytes = self.transport.receive(wait)?;
            if protocol::is_remote(&bytes)
                && protocol::request_id(&bytes).map_err(invalid_protocol)? == self.request
            {
                return Ok(bytes);
            }
        }
    }
}
