//! V2 discovery, native edits, and pull subscriptions.

use super::{Client, Snapshot, Transport, invalid, invalid_protocol};
use crate::{
    Channel, Graph, Node, Port, PortKind,
    protocol::{MAX_FRAME, MAX_PAYLOAD},
    v2::{self, Error, Reply, Request, Target},
};
use alloc::{collections::BTreeMap, string::String, vec::Vec};
use core::{num::NonZeroU32, time::Duration};
use std::{io, time::Instant};
use wavegraph_core::{InstrumentId, parameter::State};

/// Serializable control metadata, independent of the instrument's UI.
#[derive(Clone, Debug, PartialEq)]
pub struct Parameter {
    /// Stable native ID within this definition.
    pub id: u16,
    /// Public key, independent of panel layout.
    pub key: String,
    /// Display legend.
    pub label: String,
    /// Native unit. Empty for unitless controls.
    pub unit: String,
    /// Inclusive lower bound.
    pub min: f32,
    /// Inclusive upper bound.
    pub max: f32,
    /// Whether fractional values are invalid.
    pub integer: bool,
    /// Mask of [`v2::READ`], [`v2::WRITE`], and [`v2::WATCH`].
    pub operations: u8,
    /// MIDI controllers affecting this parameter, possibly shared with others.
    pub ccs: Vec<u8>,
    /// Labels in value order starting at zero. Empty for numeric parameters.
    pub choices: Vec<String>,
}

impl Parameter {
    /// Check the native domain. The endpoint also checks access and assignment.
    #[must_use]
    pub fn accepts(&self, value: f32) -> bool {
        value.is_finite()
            && (self.min..=self.max).contains(&value)
            && (!self.integer || value.fract() == 0.)
    }
}

/// Applied control state from an accepted audio block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Observation {
    /// Frame of the observation, independent of the graph revision.
    pub frame: u64,
    /// Base value, effective value, and automation ownership.
    pub state: State,
}

/// The client's last observation of one parameter on one instrument binding.
///
/// [`Client::subscribe`] starts with a [`Client::get`]. The host keeps no
/// registration. Each refresh uses a different part of [`Self::current`].
///
/// - [`Client::poll`] sends the **frame**. A newer block advances the frame
///   even if the method returns `Ok(None)` because the state was identical.
/// - [`Client::wait_for_change`] sends the **state**. An idle reply returns
///   `Ok(None)` and leaves the frame untouched. A changed reply must advance
///   the frame as well as change the state.
///
/// Both paths can skip intermediate values. After a lost reply, the next
/// read can use the same observation. After a reconnect or reassignment,
/// resolve a fresh [`Graph::target`] and subscribe again so a gesture cannot
/// follow a slot to its replacement. Stop refreshing to unsubscribe.
#[derive(Clone, Copy, Debug)]
pub struct Subscription {
    target: Target,
    id: u16,
    /// Initial snapshot, updated by [`Client::poll`] or [`Client::wait_for_change`].
    pub current: Observation,
}

impl Graph {
    /// Capture the assignment of a node borrowed from this graph.
    ///
    /// # Errors
    /// Rejects nodes from other snapshots, even with the same object index.
    pub fn target(&self, node: &Node) -> io::Result<Target> {
        if !self.nodes.iter().any(|n| core::ptr::eq(n, node)) {
            return Err(invalid("node belongs to a different snapshot"));
        }
        Ok(binding(self, node))
    }
}

fn binding(graph: &Graph, node: &Node) -> Target {
    Target {
        session: graph.session,
        revision: graph.revision,
        node: node.id,
        generation: node.generation,
    }
}

#[derive(Debug, Default)]
pub(super) struct Definitions {
    bindings: Vec<(Target, u16)>,
    cached: BTreeMap<u16, Vec<Parameter>>,
}

impl Definitions {
    fn update(&mut self, graph: &Graph) {
        let bindings = graph
            .nodes
            .iter()
            .filter_map(|n| Some((binding(graph, n), n.definition?)))
            .collect::<Vec<_>>();
        if self.bindings != bindings {
            self.cached.clear();
            self.bindings = bindings;
        }
    }
}

impl<T: Transport> Client<T> {
    /// Query the host's native operation mask. Check individual parameter
    /// permissions before exposing controls to a user.
    ///
    /// # Errors
    /// Reports timeouts, transport errors, and malformed or rejected replies.
    pub fn hello(&mut self, timeout: Duration) -> io::Result<u8> {
        match self.begin(Request::Hello, timeout)?.next()? {
            Reply::Hello { operations } => Ok(operations),
            _ => Err(invalid("expected hello")),
        }
    }

    /// Capture the active assignments and signal graph using remote v2.
    /// Use [`Self::graph_v1`] explicitly for older firmware.
    ///
    /// # Errors
    /// Rejects invalid bindings, missing or out-of-order records, inconsistent
    /// bytecode, timeouts, and transport errors. No partial snapshot is cached.
    pub fn graph(&mut self, timeout: Duration) -> io::Result<Graph> {
        let mut stream = self.begin(Request::Graph, timeout)?;
        let graph = stream.graph().map_err(|error| {
            if error.kind() == io::ErrorKind::TimedOut {
                io::Error::new(
                    error.kind(),
                    format!("{error} (graph records received: {})", stream.received),
                )
            } else {
                error
            }
        })?;
        self.definitions.update(&graph);
        Ok(graph)
    }

    /// Fetch control metadata once per definition in the active graph.
    /// A cached description conveys no guarantee that a binding is still current.
    ///
    /// # Errors
    /// Reports stale targets, unsupported controls, timeouts, transport errors,
    /// and malformed descriptions.
    pub fn describe(&mut self, target: Target, timeout: Duration) -> io::Result<Vec<Parameter>> {
        let definition = self
            .definitions
            .bindings
            .iter()
            .find_map(|&(t, d)| (t == target).then_some(d));
        if let Some(parameters) = definition.and_then(|d| self.definitions.cached.get(&d)) {
            return Ok(parameters.clone());
        }
        let mut stream = self.begin(Request::Describe(target), timeout)?;
        let mut result = Vec::<Parameter>::new();
        let mut ids = alloc::collections::BTreeSet::new();
        let mut keys = alloc::collections::BTreeSet::new();
        for _ in 0..stream.count()? {
            let (mut parameter, choices) = match stream.next()? {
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
                } => (
                    Parameter {
                        id,
                        key: key.into(),
                        label: label.into(),
                        unit: unit.into(),
                        min,
                        max,
                        integer,
                        operations,
                        ccs: ccs.into(),
                        choices: Vec::new(),
                    },
                    choices,
                ),
                _ => return Err(invalid("expected parameter")),
            };
            if !ids.insert(parameter.id) || !keys.insert(parameter.key.clone()) {
                return Err(invalid("duplicate parameter ID or key"));
            }
            for _ in 0..choices {
                match stream.next()? {
                    Reply::Choice(name) if !parameter.choices.iter().any(|s| s == name) => {
                        parameter.choices.push(name.into())
                    }
                    _ => return Err(invalid("missing or duplicate parameter choice")),
                }
            }
            result.push(parameter);
        }
        stream.end()?;
        if let Some(d) = definition {
            self.definitions.cached.insert(d, result.clone());
        }
        Ok(result)
    }

    /// Ask the instrument how its current MIDI mapping interprets a CC.
    /// This performs no edit and returns every affected native ID and value.
    ///
    /// # Errors
    /// Reports invalid MIDI, rejected requests, timeouts, and transport errors.
    pub fn explain(
        &mut self,
        target: Target,
        cc: u8,
        value: u8,
        timeout: Duration,
    ) -> io::Result<Vec<(u16, f32)>> {
        let mut stream = self.begin(Request::Explain(target, cc, value), timeout)?;
        let mut result = Vec::new();
        let mut seen = alloc::collections::BTreeSet::new();
        for _ in 0..stream.count()? {
            match stream.next()? {
                Reply::Mapped(id, value) if seen.insert(id) => result.push((id, value)),
                _ => return Err(invalid("missing or duplicate MIDI mapping")),
            }
        }
        stream.end()?;
        Ok(result)
    }

    /// Read an applied value without taking manual ownership.
    ///
    /// # Errors
    /// Reports invalid or stale targets, missing state, timeouts, and I/O errors.
    pub fn get(&mut self, target: Target, id: u16, timeout: Duration) -> io::Result<Observation> {
        match self.begin(Request::Get(target, id), timeout)?.next()? {
            Reply::Value { frame, state } => Ok(Observation { frame, state }),
            _ => Err(invalid("expected applied parameter value")),
        }
    }

    /// Queue an assignment-checked edit in native units. Success confirms
    /// submission only. Observe subsequent accepted blocks for applied state.
    /// This operation never sends a channel-wide CC or retries an edit.
    ///
    /// # Errors
    /// Reports an invalid edit, rejected request, timeout, or transport error.
    /// A timeout leaves the outcome unknown.
    pub fn set(
        &mut self,
        target: Target,
        id: u16,
        value: f32,
        timeout: Duration,
    ) -> io::Result<()> {
        match self
            .begin(Request::Set(target, id, value), timeout)?
            .next()?
        {
            Reply::Queued => Ok(()),
            _ => Err(invalid("expected queued edit receipt")),
        }
    }

    /// Read the latest full state if the endpoint has accepted a newer block.
    /// Intermediate changes are coalesced, including across lost replies.
    ///
    /// # Errors
    /// Reports stale bindings, timeouts, transport errors, or invalid replies.
    pub fn watch(
        &mut self,
        target: Target,
        id: u16,
        after_frame: u64,
        timeout: Duration,
    ) -> io::Result<Option<Observation>> {
        match self
            .begin(Request::Watch(target, id, after_frame), timeout)?
            .next()?
        {
            Reply::Value { frame, state } if frame > after_frame => {
                Ok(Some(Observation { frame, state }))
            }
            Reply::Unchanged => Ok(None),
            _ => Err(invalid("expected a newer observation or unchanged marker")),
        }
    }

    /// Start with a full read. Refresh on demand with [`Self::poll`] or
    /// [`Self::wait_for_change`]. Neither generates unsolicited MIDI messages.
    ///
    /// # Errors
    /// Reports the same errors as [`Self::get`].
    pub fn subscribe(
        &mut self,
        target: Target,
        id: u16,
        timeout: Duration,
    ) -> io::Result<Subscription> {
        Ok(Subscription {
            target,
            id,
            current: self.get(target, id, timeout)?,
        })
    }

    /// Return changes in value or ownership, advancing past identical blocks.
    ///
    /// # Errors
    /// Reports the same errors as [`Self::watch`]. After disconnection or
    /// assignment changes, refresh the graph and start a new subscription.
    pub fn poll(
        &mut self,
        sub: &mut Subscription,
        timeout: Duration,
    ) -> io::Result<Option<Observation>> {
        let Some(next) = self.watch(sub.target, sub.id, sub.current.frame, timeout)? else {
            return Ok(None);
        };
        let previous = core::mem::replace(&mut sub.current, next);
        Ok((next.state != previous.state).then_some(next))
    }

    /// Long poll a host advertising [`v2::WAIT`] for a change in base,
    /// effective value, or owner. The host waits up to half the I/O timeout
    /// (at most 500 ms), leaving time for transport and scheduling.
    /// `Ok(None)` means the host answered without observing a change. Retry
    /// with the same subscription. Intermediate changes can coalesce.
    ///
    /// # Errors
    /// Reports timeouts below 2 ms, stale bindings, I/O errors, and invalid replies.
    /// A failed exchange leaves the subscription untouched.
    pub fn wait_for_change(
        &mut self,
        sub: &mut Subscription,
        timeout: Duration,
    ) -> io::Result<Option<Observation>> {
        let current = sub.current;
        let watch = v2::Watch {
            state: current.state,
            wait_ms: u16::try_from(timeout.as_millis() / 2)
                .unwrap_or(u16::MAX)
                .min(v2::MAX_WAIT_MS),
        };
        let query = Request::Wait(sub.target, sub.id, watch);
        match self.begin(query, timeout)?.next()? {
            Reply::Value { frame, state } if frame > current.frame && state != current.state => {
                sub.current = Observation { frame, state };
                Ok(Some(sub.current))
            }
            Reply::Unchanged => Ok(None),
            _ => Err(invalid("expected changed state or unchanged marker")),
        }
    }

    fn begin(&mut self, request: Request, timeout: Duration) -> io::Result<Stream<'_, T>> {
        let deadline = super::deadline(timeout)?;
        let mut frame = [0; MAX_FRAME];
        let n = v2::encode_request(self.next_request(), request, &mut frame)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        self.transport.send(&frame[..n])?;
        Ok(Stream {
            client: self,
            deadline,
            received: 0,
            scratch: [0; MAX_PAYLOAD],
        })
    }
}

/// One correlated reply stream with a deadline covering all its records.
struct Stream<'a, T> {
    client: &'a mut Client<T>,
    deadline: Instant,
    received: usize,
    scratch: [u8; MAX_PAYLOAD],
}

impl<T: Transport> Stream<'_, T> {
    fn next(&mut self) -> io::Result<Reply<'_>> {
        let bytes = self.client.receive_reply(self.deadline)?;
        let (_, reply) = v2::decode_reply(&bytes, &mut self.scratch).map_err(invalid_protocol)?;
        self.received = self.received.saturating_add(1);
        match reply {
            Reply::Error(reason) => Err(rejection(reason)),
            _ => Ok(reply),
        }
    }

    fn count(&mut self) -> io::Result<u16> {
        match self.next()? {
            Reply::Count(n) => Ok(n),
            _ => Err(invalid("missing record count")),
        }
    }

    fn end(&mut self) -> io::Result<()> {
        match self.next()? {
            Reply::End => Ok(()),
            _ => Err(invalid("unexpected record before end of response")),
        }
    }

    fn graph(&mut self) -> io::Result<Graph> {
        let Reply::Begin {
            session,
            revision,
            first_frame,
            nodes,
            code_len,
            outputs,
        } = self.next()?
        else {
            return Err(invalid("expected graph header"));
        };
        let mut snapshot = Snapshot::new(
            session,
            revision,
            first_frame,
            usize::from(nodes),
            code_len,
            outputs,
        );
        for _ in 0..nodes {
            snapshot.graph.nodes.push(self.node()?);
        }
        while snapshot.graph.program.len() < snapshot.code_len {
            match self.next()? {
                Reply::Code(offset, bytes) if snapshot.accepts_code(offset, bytes) => {
                    snapshot.graph.program.extend_from_slice(bytes)
                }
                _ => return Err(invalid("missing, reordered, or oversized signal program")),
            }
        }
        self.end()?;
        snapshot.finish()
    }

    fn node(&mut self) -> io::Result<Node> {
        let Reply::Node {
            id,
            generation,
            channel,
            serial,
            track,
            definition,
            inputs,
            outputs,
            kind,
        } = self.next()?
        else {
            return Err(invalid("expected graph node"));
        };
        let instance = serial
            .and_then(NonZeroU32::new)
            .map(|n| InstrumentId::from_number(kind.into(), n));
        let kind = kind.into();
        let alias = match self.next()? {
            Reply::Alias(alias) => alias.into(),
            _ => return Err(invalid("missing node alias")),
        };
        Ok(Node {
            id,
            generation,
            alias,
            kind,
            instance,
            track: track.and_then(NonZeroU32::new),
            definition,
            midi_channel: channel
                .map(|ch| Channel::new(ch.saturating_add(1)))
                .transpose()?,
            inlets: self.ports(inputs)?,
            outlets: self.ports(outputs)?,
        })
    }

    fn ports(&mut self, count: u8) -> io::Result<Vec<Port>> {
        (0..count)
            .map(|_| match self.next()? {
                Reply::Port { signal, name } => Ok(Port {
                    kind: if signal {
                        PortKind::Signal
                    } else {
                        PortKind::Message
                    },
                    name: name.map(String::from),
                }),
                _ => Err(invalid("missing node port")),
            })
            .collect()
    }
}

pub(super) fn rejection(reason: Error) -> io::Error {
    let (kind, message) = match reason {
        Error::Busy => (io::ErrorKind::WouldBlock, "target is busy"),
        Error::NotReady => (
            io::ErrorKind::WouldBlock,
            "no applied audio block available",
        ),
        Error::Stale => (
            io::ErrorKind::NotFound,
            "assignment changed, query the graph again",
        ),
        Error::Unsupported => (
            io::ErrorKind::Unsupported,
            "operation unavailable for this target",
        ),
        Error::Invalid => (
            io::ErrorKind::InvalidInput,
            "invalid control, value, or request",
        ),
    };
    io::Error::new(kind, message)
}
