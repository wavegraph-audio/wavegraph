//! Bounded v2 reply cursors. Port labels come from the WGL build, in exactly
//! the order used to bind the nine native processes.

use super::{Applied, BINDINGS, CODE_CHUNK, NODES, Probe, Snapshot, routing};
use crate::{
    instrument::Part,
    panel::{RackBindings, TrackBinding},
};
use wavegraph_remote::{
    discovery,
    v2::{self, Error, READ, Reply, Request, Target, WATCH, WRITE},
};

const OPERATIONS: u8 = READ | WRITE | WATCH | v2::WAIT;

#[derive(Clone, Copy)]
pub(crate) struct Edit {
    track: TrackBinding,
    id: u16,
    value: f32,
}

impl Edit {
    pub(crate) fn event(self, epoch: u32) -> crate::keys::MidiEvent {
        crate::keys::MidiEvent {
            epoch,
            generation: self.track.generation,
            channel: self.track.strip,
            action: crate::keys::InputAction::Native(self.id, self.value),
        }
    }
}

enum Record {
    Begin,
    Node(u8),
    Alias(u8),
    Port(u8, usize),
    Code(usize),
    End,
}

enum Stream {
    Graph {
        session: u32,
        revision: u32,
        first_frame: u64,
        applied: Applied,
        cursor: Record,
    },
    Definition(Request, Part, usize),
    Read {
        request: Request,
        target: Target,
        parameter: u16,
        observed: bool,
    },
    Single(Reply<'static>),
}

pub(super) struct Service {
    id: u32,
    stream: Stream,
}

impl Snapshot {
    fn resolve(&self, session: u32, target: Target) -> Result<TrackBinding, Error> {
        let applied = self.applied.ok_or(Error::NotReady)?;
        if target.session != session || target.revision != self.revision {
            return Err(Error::Stale);
        }
        let track = applied
            .tracks
            .get(usize::from(target.node))
            .ok_or(Error::Unsupported)?;
        if track.generation != target.generation {
            return Err(Error::Stale);
        }
        if track.instrument.kind.descriptors().is_empty() {
            return Err(Error::Unsupported);
        }
        Ok(*track)
    }

    pub(crate) fn pending_probe(&self) -> Option<Probe> {
        self.probe.filter(|p| p.state.is_none())
    }

    pub(crate) fn accept(&mut self, probe: Option<Probe>, frame: u64) {
        if let (Some(ready), Some(pending)) = (probe, self.pending_probe())
            && ready.target == pending.target
            && ready.parameter == pending.parameter
        {
            self.probe = Some(ready);
            self.frame = frame;
        }
    }

    pub(crate) fn cancel_probe(&mut self) {
        self.probe = None;
    }
}

impl Service {
    pub(super) fn start(
        id: u32,
        request: Request,
        snapshot: &Snapshot,
        session: u32,
        enqueue: impl FnOnce(Edit) -> bool,
    ) -> Self {
        let begin = || -> Result<Stream, Error> {
            Ok(match request {
                Request::Hello => Stream::Single(Reply::Hello {
                    operations: OPERATIONS,
                }),
                Request::Graph => Stream::Graph {
                    session,
                    revision: snapshot.revision,
                    first_frame: snapshot.first_frame,
                    applied: snapshot.applied.ok_or(Error::NotReady)?,
                    cursor: Record::Begin,
                },
                Request::Describe(t) | Request::Explain(t, ..) => {
                    Stream::Definition(request, snapshot.resolve(session, t)?.instrument.kind, 0)
                }
                Request::Set(t, id, value) => {
                    let track = snapshot.resolve(session, t)?;
                    let d = discovery::find(track.instrument.kind.descriptors(), id, WRITE)?;
                    if !d.accepts(value) {
                        return Err(Error::Invalid);
                    }
                    if !enqueue(Edit { track, id, value }) {
                        return Err(Error::Busy);
                    }
                    Stream::Single(Reply::Queued)
                }
                Request::Get(t, id) | Request::Watch(t, id, _) | Request::Wait(t, id, _) => {
                    let part = snapshot.resolve(session, t)?.instrument.kind;
                    let op = if matches!(request, Request::Get(..)) {
                        READ
                    } else {
                        WATCH
                    };
                    discovery::find(part.descriptors(), id, op)?;
                    Stream::Read {
                        request,
                        target: t,
                        parameter: id,
                        observed: false,
                    }
                }
            })
        };
        Self {
            id,
            stream: begin().unwrap_or_else(|e| Stream::Single(Reply::Error(e))),
        }
    }

    pub(super) fn poll(&mut self, snapshot: &mut Snapshot, session: u32, elapsed_ms: u32) {
        let Stream::Read {
            request,
            target,
            parameter,
            ref mut observed,
        } = self.stream
        else {
            return;
        };
        let limit_ms = match request {
            Request::Wait(_, _, watch) => watch.wait_ms,
            _ => v2::MAX_WAIT_MS, // Bound ordinary reads even if the worker has stalled.
        };
        let expired = elapsed_ms >= u32::from(limit_ms);
        let answer = if let Err(e) = snapshot.resolve(session, target) {
            Reply::Error(e)
        } else if let Some(probe) = &mut snapshot.probe
            && let Some(state) = probe.state
            && probe.target == target
            && probe.parameter == parameter
        {
            let Some(reply) = discovery::observe(request, snapshot.frame, state, expired) else {
                // Reuse the same probe on a later block. Keep the original
                // deadline, even if the worker keeps publishing identical values.
                *observed = true;
                probe.state = None;
                return;
            };
            reply
        } else if expired && *observed {
            // The deadline fell between an unchanged sample and the next block.
            Reply::Unchanged
        } else if expired {
            Reply::Error(Error::NotReady)
        } else {
            snapshot.probe = Some(Probe {
                target,
                parameter,
                state: None,
            });
            return;
        };
        snapshot.cancel_probe();
        self.stream = Stream::Single(answer);
    }

    pub(super) fn reading(&self) -> bool {
        matches!(self.stream, Stream::Read { .. })
    }

    /// Encode a single record. A pending read cannot emit a value until
    /// ALNK0 acknowledges a completed block with that parameter.
    pub(super) fn prepare(&mut self, tx: &mut [u8]) -> (usize, bool) {
        let (reply, single) = match &mut self.stream {
            Stream::Read { .. } => return (0, false),
            Stream::Single(reply) => (*reply, true),
            Stream::Definition(request, part, index) => {
                let d = discovery::record(*request, part.descriptors(), OPERATIONS, *index);
                *index = index.saturating_add(1);
                (d, false)
            }
            Stream::Graph {
                session,
                revision,
                first_frame,
                applied,
                cursor,
            } => {
                let route = routing(applied.half_gain);
                let reply = match *cursor {
                    Record::Begin => {
                        *cursor = Record::Node(0);
                        Reply::Begin {
                            session: *session,
                            revision: *revision,
                            first_frame: *first_frame,
                            nodes: u16::try_from(NODES).expect("nine nodes"),
                            code_len: u16::try_from(route.code.len())
                                .expect("small built-in graph"),
                            outputs: &route.outputs,
                        }
                    }
                    Record::Node(id) => {
                        let i = usize::from(id);
                        let assigned = applied.tracks.get(i);
                        *cursor = Record::Alias(id);
                        Reply::Node {
                            id,
                            generation: assigned.map_or(0, |t| t.generation),
                            channel: assigned.map(|t| t.strip as u8),
                            serial: assigned.map(|t| t.instrument.number()),
                            track: RackBindings::TRACKS.get(i).map(|t| t.number()),
                            kind: assigned
                                .map_or(BINDINGS[i].kind, |t| super::kind(t.instrument.kind).0),
                            definition: assigned
                                .map(|t| t.instrument.kind)
                                .filter(|p| !p.descriptors().is_empty())
                                .map(|p| u16::from(p as u8)),
                            inputs: u8::try_from(BINDINGS[i].inlets.len())
                                .expect("bounded port count"),
                            outputs: u8::try_from(BINDINGS[i].outlets.len())
                                .expect("bounded port count"),
                        }
                    }
                    Record::Alias(id) => {
                        *cursor = following(id, 0);
                        Reply::Alias(BINDINGS[usize::from(id)].alias)
                    }
                    Record::Port(id, index) => {
                        *cursor = following(id, index.saturating_add(1));
                        let node = &BINDINGS[usize::from(id)];
                        let kind = node.inlets.get(index).copied().unwrap_or_else(|| {
                            node.outlets[index.saturating_sub(node.inlets.len())]
                        });
                        Reply::Port {
                            signal: kind == 0,
                            name: Some(node.names[index]),
                        }
                    }
                    Record::Code(offset) => {
                        let end = offset.saturating_add(CODE_CHUNK).min(route.code.len());
                        *cursor = if end == route.code.len() {
                            Record::End
                        } else {
                            Record::Code(end)
                        };
                        Reply::Code(
                            u16::try_from(offset).expect("small graph"),
                            &route.code[offset..end],
                        )
                    }
                    Record::End => Reply::End,
                };
                return encode(self.id, reply, tx, false);
            }
        };
        encode(self.id, reply, tx, single)
    }
}

fn following(id: u8, index: usize) -> Record {
    if index < BINDINGS[usize::from(id)].names.len() {
        Record::Port(id, index)
    } else if usize::from(id.saturating_add(1)) < NODES {
        Record::Node(id.saturating_add(1))
    } else {
        Record::Code(0)
    }
}

fn encode(id: u32, reply: Reply<'_>, tx: &mut [u8], single: bool) -> (usize, bool) {
    match v2::encode_reply(id, reply, tx) {
        Ok(len) => (len, single || matches!(reply, Reply::End | Reply::Error(_))),
        Err(_) => (
            v2::encode_reply(id, Reply::Error(Error::Invalid), tx).expect("bounded error"),
            true,
        ),
    }
}
