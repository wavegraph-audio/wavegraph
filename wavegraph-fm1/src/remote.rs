//! Bounded discovery of the graph last accepted by the audio output.

mod controls;
mod service;
pub(crate) use controls::Probe;
use service::{Edit, Service};
use wavegraph_remote::v2;

use crate::{
    instrument::{Part, routing},
    panel::{CHANNELS, RackBindings, TrackBinding},
    sequencer::{SeqPage, Sequencer, save::SaveStatus},
};
use core::fmt::Write as _;
use fm1::usb_midi::{SysEx, SysExTx};
use heapless::String;
#[cfg(test)]
use wavegraph_remote::protocol::decode;
use wavegraph_remote::protocol::{
    ErrorCode, GraphRequest, MAX_FRAME, MAX_PAYLOAD, Message, NodeRef, SnapshotMeta, encode,
    snapshot_request,
};

const NODES: usize = 9;
const CODE_CHUNK: usize = 48;

/// Both protocols share the fixed rack's immutable XIP catalog. The host
/// integration test checks every port against the actual bound processors.
struct Binding {
    alias: &'static str,
    kind: &'static str,
    inlets: &'static [u8],
    outlets: &'static [u8],
    names: &'static [&'static str],
}

static BINDINGS: [Binding; NODES] = include!(concat!(env!("OUT_DIR"), "/rack-ports.rs"));

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Applied {
    tracks: [TrackBinding; CHANNELS],
    half_gain: bool,
}

/// Only successful DAC submissions publish this small control-side copy.
#[derive(Clone, Copy, Debug, Default)]
pub struct Snapshot {
    applied: Option<Applied>,
    revision: u32,
    first_frame: u64,
    probe: Option<Probe>,
    frame: u64,
}

impl Snapshot {
    pub(super) fn publish(&mut self, rack: &RackBindings, half_gain: bool, first_frame: u64) {
        let next = Applied {
            tracks: rack.tracks(),
            half_gain,
        };
        if self.applied != Some(next) {
            self.applied = Some(next);
            self.revision = self.revision.wrapping_add(1);
            self.first_frame = first_frame;
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Stage {
    Begin,
    Node(u8),
    Code(usize),
    End,
}

#[derive(Clone, Copy, Debug)]
struct Reply {
    request: u32,
    session: u32,
    revision: u32,
    first_frame: u64,
    applied: Applied,
    stage: Stage,
    instance_names: bool,
}

enum Transfer {
    Legacy(Reply),
    V2(Service),
}

/// One captured snapshot and one bounded SysEx record in each direction.
pub(super) struct Responder {
    rx: SysEx<MAX_FRAME>,
    tx: SysExTx<MAX_FRAME>,
    reply: Option<Transfer>,
    busy_v2: Option<u32>,
    error: Option<(u32, ErrorCode)>,
}

impl Responder {
    pub(super) fn new() -> Self {
        Self {
            rx: SysEx::new(),
            tx: SysExTx::new(),
            reply: None,
            busy_v2: None,
            error: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.rx.reset();
        self.tx.reset();
        self.reply = None;
        self.busy_v2 = None;
        self.error = None;
    }

    pub(super) fn pending(&self) -> bool {
        self.tx.pending() || self.reply.is_some() || self.error.is_some() || self.busy_v2.is_some()
    }

    pub(super) fn reading(&self) -> bool {
        matches!(&self.reply, Some(Transfer::V2(service)) if service.reading())
    }

    pub(super) fn poll_read(&mut self, snapshot: &mut Snapshot, session: u32, elapsed_ms: u32) {
        if let Some(Transfer::V2(service)) = &mut self.reply {
            service.poll(snapshot, session, elapsed_ms);
        }
    }

    /// Other channel messages and SysEx must wait until this record's F7.
    pub(super) fn frame_open(&self) -> bool {
        self.tx.frame_open()
    }

    /// Observe cable-zero SysEx; normal MIDI is still handled by the input task.
    #[cfg(test)]
    pub(super) fn receive(&mut self, packet: [u8; 4], snapshot: Snapshot, session: u32) {
        self.receive_with_bank(packet, snapshot, session, |_| false, |_, _, _| 0);
    }

    // Keep SysEx parsing out of the SOFT2 dispatcher. With the pi32v2
    // Rust 1.100.0-1 backend, inlining this into the USB task can lose
    // the queue pointer before the first dequeue, even at boot.
    #[inline(never)]
    pub(super) fn receive_with_bank(
        &mut self,
        packet: [u8; 4],
        snapshot: Snapshot,
        session: u32,
        enqueue: impl FnOnce(Edit) -> bool,
        bank_reply: impl FnOnce(u32, wavegraph_remote::bank::Record<'_>, &mut [u8]) -> usize,
    ) {
        let pending = self.pending();
        let Some(frame) = self.rx.push(packet) else {
            return;
        };
        let mut scratch = [0; MAX_PAYLOAD];
        if v2::is_v2(frame) {
            if let Ok((id, request)) = v2::decode_request(frame, &mut scratch) {
                if pending {
                    self.busy_v2.get_or_insert(id);
                } else {
                    self.reply = Some(Transfer::V2(Service::start(
                        id, request, &snapshot, session, enqueue,
                    )));
                }
            }
            return;
        }
        if wavegraph_remote::bank::is_bank(frame) {
            if let Ok((id, record)) = wavegraph_remote::bank::decode(frame, &mut scratch) {
                if pending {
                    self.error.get_or_insert((id, ErrorCode::Busy));
                } else {
                    let _ = self.tx.try_encode(|out| bank_reply(id, record, out));
                }
            }
            return;
        }
        let Some((request, query)) = snapshot_request(frame) else {
            return;
        };
        if pending {
            self.error.get_or_insert((request, ErrorCode::Busy));
        } else if query == GraphRequest::Unsupported {
            self.error = Some((request, ErrorCode::Unsupported));
        } else if let Some(applied) = snapshot.applied {
            self.reply = Some(Transfer::Legacy(Reply {
                request,
                session,
                revision: snapshot.revision,
                first_frame: snapshot.first_frame,
                applied,
                stage: Stage::Begin,
                instance_names: query == GraphRequest::Instances,
            }));
        } else {
            self.error = Some((request, ErrorCode::NotReady));
        }
    }

    /// Offer a prefix of exactly one record. Advance only by the accepted count.
    pub(super) fn send_with(
        &mut self,
        output: &mut [[u8; 4]],
        send: impl FnOnce(&[[u8; 4]]) -> usize,
    ) -> usize {
        if !self.tx.pending() {
            self.prepare();
        }
        self.tx.send_with(output, send)
    }

    fn prepare(&mut self) {
        if let Some(Transfer::V2(service)) = &mut self.reply {
            // A live read may still be waiting for the next audio snapshot.
            let mut done = false;
            let _ = self.tx.try_encode(|out| {
                let (len, complete) = service.prepare(out);
                done = complete;
                len
            });
            if done {
                self.reply = None;
            }
            return;
        }
        let Some(Transfer::Legacy(reply)) = &mut self.reply else {
            if let Some(id) = self.busy_v2.take() {
                let _ = self.tx.try_encode(|out| {
                    v2::encode_reply(id, v2::Reply::Error(v2::Error::Busy), out)
                        .expect("bounded error record")
                });
                return;
            }
            if let Some((request, error)) = self.error.take() {
                let _ = self.tx.try_encode(|out| {
                    encode(request, Message::Error(error), out).expect("bounded error record")
                });
            }
            return;
        };
        let route = routing(reply.applied.half_gain);
        let code = route.code;
        let mut alias = String::<32>::new();
        let message = match reply.stage {
            Stage::Begin => {
                reply.stage = Stage::Node(0);
                Message::Begin {
                    meta: SnapshotMeta {
                        session: reply.session,
                        revision: reply.revision,
                        first_frame: reply.first_frame,
                        nodes: u8::try_from(NODES).expect("nine graph objects"),
                        code_len: u16::try_from(code.len()).expect("small built-in graph"),
                    },
                    outputs: &route.outputs,
                }
            }
            Stage::Node(id) => {
                reply.stage = if usize::from(id) + 1 == NODES {
                    Stage::Code(0)
                } else {
                    Stage::Node(id.saturating_add(1))
                };
                Message::Node(node(id, &reply.applied, reply.instance_names, &mut alias))
            }
            Stage::Code(offset) => {
                let end = offset.saturating_add(CODE_CHUNK).min(code.len());
                reply.stage = if end == code.len() {
                    Stage::End
                } else {
                    Stage::Code(end)
                };
                Message::Code {
                    offset: u16::try_from(offset).expect("small built-in graph"),
                    bytes: &code[offset..end],
                }
            }
            Stage::End => Message::End,
        };
        let _ = self.tx.try_encode(|out| {
            encode(reply.request, message, out).expect("bounded built-in graph record")
        });
        if message == Message::End {
            self.reply = None;
        }
    }
}

fn kind(part: Part) -> (&'static str, &'static str) {
    match part {
        Part::Mono => ("mono", "wavegraph-monosynth"),
        Part::Organ => ("organ", "wavegraph-organ"),
        Part::Bass => ("tb303", "wavegraph-303"),
        Part::Tr909 => ("tr909", "wavegraph-909"),
        Part::Tr808 => ("tr808", "wavegraph-808"),
        Part::Supersaw => ("supersaw", "wavegraph-supersaw"),
        Part::Wavetable => ("wavetable", "wavegraph-wavetable"),
        Part::Fm => ("fm", "wavegraph-fm"),
        Part::Sampler => ("sampler", "wavegraph-sampler"),
        Part::Hoover => ("hoover", "wavegraph-hoover"),
        Part::Guitar => ("guitar", "wavegraph-guitar"),
        Part::Polysynth => ("polysynth", "wavegraph-polysynth"),
    }
}

fn node<'a>(
    id: u8,
    applied: &Applied,
    instance_names: bool,
    alias: &'a mut String<32>,
) -> NodeRef<'a> {
    let i = usize::from(id);
    let (name, kind, generation, midi_channel) = if let Some(track) = applied.tracks.get(i) {
        let (name, kind) = kind(track.instrument.kind);
        (name, kind, track.generation, Some(track.strip as u8))
    } else {
        let name = BINDINGS[i].alias;
        let kind = if id == 7 {
            "wavegraph-fm1"
        } else {
            "wavegraph-fx"
        };
        (name, kind, 0, None)
    };
    alias.push_str(name).expect("short built-in alias");
    if let Some(track) = applied.tracks.get(i) {
        if instance_names {
            write!(alias.as_mut_view(), "_{}", track.instrument.number())
                .expect("bounded kind and ten decimal digits");
        } else {
            let duplicate = applied.tracks[..i]
                .iter()
                .filter(|old| old.instrument.kind == track.instrument.kind)
                .count();
            if duplicate != 0 {
                write!(alias.as_mut_view(), "{}", duplicate.saturating_add(1))
                    .expect("four possible instances");
            }
        }
    }
    let ports = &BINDINGS[i];
    NodeRef {
        id,
        generation,
        alias,
        kind,
        midi_channel,
        inlets: ports.inlets,
        outlets: ports.outlets,
    }
}

/// MIDI Start and Stop are applied by the existing panel transport owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TransportCommand {
    Start,
    Stop,
}

/// Transport survives a note-queue overflow, but never a USB session change.
#[derive(Clone, Copy, Debug, Default)]
pub struct TransportInbox {
    session: Option<u32>,
    pending: Option<TransportCommand>,
}

impl TransportInbox {
    pub(super) fn connect(&mut self, session: Option<u32>) {
        if self.session != session {
            self.session = session;
            self.pending = None;
        }
    }

    pub(super) fn receive(&mut self, command: TransportCommand) {
        if self.session.is_some() {
            self.pending = Some(command);
        }
    }

    pub(super) fn take(&mut self) -> Option<TransportCommand> {
        self.pending.take()
    }
}

impl TransportCommand {
    pub(super) fn decode([header, status, _, _]: [u8; 4]) -> Option<Self> {
        match (header, status) {
            (15, 0xfa) => Some(Self::Start),
            (15, 0xfc) => Some(Self::Stop),
            _ => None,
        }
    }

    pub(super) fn apply(self, seq: &mut Sequencer) {
        if seq.save == SaveStatus::Saving {
            return;
        }
        match self {
            Self::Start => {
                if seq.transport.playing() {
                    seq.transport.toggle();
                }
                seq.transport.toggle();
            }
            Self::Stop if seq.transport.playing() => seq.transport.toggle(),
            Self::Stop => (),
        }
        if !seq.transport.playing() && seq.page == Some(SeqPage::Record) {
            seq.back();
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::panic,
    clippy::std_instead_of_alloc,
    reason = "Host tests use small fixture indices and fail on unexpected wire records."
)]
mod tests {
    use super::*;
    use crate::panel::{Channel, Navigation};
    use std::vec::Vec;

    fn snapshot() -> Snapshot {
        let mut snapshot = Snapshot::default();
        snapshot.publish(&Navigation::INITIAL.rack, false, 256);
        snapshot
    }

    #[test]
    fn native_edits_keep_precision_and_cannot_follow_a_replacement() {
        use crate::{instrument::Track, keys::Keys};
        use v2::{Error, Reply, Request, Target};
        let target = Target {
            session: 9,
            revision: 1,
            node: 0,
            generation: 0,
        };
        let mut out = [0; MAX_FRAME];
        let mut scratch = [0; MAX_PAYLOAD];
        let mut keys = Keys::<1>::new();
        let mut rack = Navigation::INITIAL.rack;
        let mut tracks = Track::rack(rack.assignments);
        let saved = tracks[1];
        for (t, value, reply) in [
            (
                Target {
                    session: 8,
                    ..target
                },
                450.,
                Reply::Error(Error::Stale),
            ),
            (
                Target {
                    generation: 1,
                    ..target
                },
                450.,
                Reply::Error(Error::Stale),
            ),
            (
                Target {
                    revision: 2,
                    ..target
                },
                450.,
                Reply::Error(Error::Stale),
            ),
            (target, 8001., Reply::Error(Error::Invalid)),
            (target, 315.125, Reply::Queued),
            (target, 315.25, Reply::Queued),
        ] {
            let mut event = None;
            let mut service =
                Service::start(1, Request::Set(t, 74, value), &snapshot(), 9, |edit| {
                    event = Some(edit.event(5));
                    true
                });
            let (len, done) = service.prepare(&mut out);
            assert!(done);
            assert_eq!(v2::decode_reply(&out[..len], &mut scratch), Ok((1, reply)));
            assert_eq!(event.is_some(), reply == Reply::Queued);
            keys.drain_midi(&mut tracks, event.into_iter(), || 5);
            if reply == Reply::Queued {
                assert_eq!(tracks[0].bass.program(tracks[0].voice).cutoff_hz, value);
                assert_eq!(tracks[1], saved);
            }
        }
        let mut pending = None;
        Service::start(2, Request::Set(target, 74, 777.), &snapshot(), 9, |edit| {
            pending = Some(edit.event(5));
            true
        });
        assert!(rack.replace(Channel::One, Part::Tr808));
        tracks[0].reassign(Channel::One, rack.assignments[0]);
        let original = tracks[0];
        keys.drain_midi(&mut tracks, pending.into_iter(), || 5);
        assert_eq!(tracks[0], original);
    }

    #[test]
    fn watches_require_an_accepted_block_and_expire_when_the_rack_changes() {
        use v2::{Error, Reply, Request, Target};
        use wavegraph_core::parameter::State;

        let target = Target {
            session: 9,
            revision: 1,
            node: 0,
            generation: 0,
        };
        let state = State::program(315.125);
        let mut out = [0; MAX_FRAME];
        let mut scratch = [0; MAX_PAYLOAD];
        for (after, expired, replaced, expected) in [
            (256, false, false, Reply::Value { frame: 384, state }),
            (384, false, false, Reply::Unchanged),
            (512, false, false, Reply::Error(Error::Stale)),
            (256, true, false, Reply::Error(Error::NotReady)),
            (256, false, true, Reply::Error(Error::Stale)),
        ] {
            let mut current = snapshot();
            let mut service =
                Service::start(1, Request::Watch(target, 74, after), &current, 9, |_| {
                    panic!("watch cannot edit a parameter")
                });
            service.poll(&mut current, 9, 0);
            let mut probe = current.pending_probe().expect("requested watch");
            probe.state = Some(state);
            assert_eq!(service.prepare(&mut out), (0, false));
            if !expired {
                current.accept(Some(probe), 384);
            }
            if replaced {
                let mut rack = Navigation::INITIAL.rack;
                assert!(rack.replace(Channel::One, Part::Tr808));
                current.publish(&rack, false, 512);
            }
            service.poll(&mut current, 9, if expired { 500 } else { 5 });
            assert!(current.probe.is_none());
            let (len, done) = service.prepare(&mut out);
            assert!(done);
            assert_eq!(
                v2::decode_reply(&out[..len], &mut scratch),
                Ok((1, expected))
            );
        }
    }

    #[test]
    fn long_polls_rearm_until_a_change_deadline_or_replacement() {
        use v2::{Error, Reply, Request, Target, Watch};
        use wavegraph_core::parameter::{ParameterOwner, State};

        let target = Target {
            session: 9,
            revision: 1,
            node: 0,
            generation: 0,
        };
        let state = State::program(315.125);
        let clip = State {
            owner: ParameterOwner::Clip,
            ..state
        };
        let watch = Watch {
            state,
            wait_ms: 100,
        };
        for (samples, elapsed, last, replaced, expected) in [
            (
                2,
                20,
                Some(clip),
                false,
                Reply::Value {
                    frame: 640,
                    state: clip,
                },
            ),
            (2, 100, Some(state), false, Reply::Unchanged),
            (2, 100, None, false, Reply::Unchanged),
            (2, 100, None, true, Reply::Error(Error::Stale)),
            (0, 100, None, false, Reply::Error(Error::NotReady)),
        ] {
            let mut current = snapshot();
            let mut responder = Responder::new();
            send_v2(&mut responder, current, Request::Wait(target, 74, watch));
            responder.poll_read(&mut current, 9, 0);
            for (frame, ms) in [(384, 5), (512, 10)].into_iter().take(samples) {
                let mut probe = current.pending_probe().expect("watching cutoff");
                probe.state = Some(state);
                current.accept(Some(probe), frame);
                responder.poll_read(&mut current, 9, ms);
                assert_eq!(
                    responder.send_with(&mut [[0; 4]; 1], |events| events.len()),
                    0
                );
                assert!(!responder.frame_open());
                assert!(responder.reading());
            }
            let mut probe = current.pending_probe().expect("still watching");
            if let Some(next) = last {
                probe.state = Some(next);
                current.accept(Some(probe), 640);
            }
            if replaced {
                let mut rack = Navigation::INITIAL.rack;
                assert!(rack.replace(Channel::One, Part::Tr808));
                current.publish(&rack, false, 640);
            }
            responder.poll_read(&mut current, 9, elapsed);
            assert!(current.probe.is_none());
            let records = drain(&mut responder);
            assert_eq!(records.len(), 1);
            assert_eq!(
                v2::decode_reply(&records[0], &mut [0; MAX_PAYLOAD]),
                Ok((3, expected))
            );
        }
    }

    fn send_v2(target: &mut Responder, current: Snapshot, query: v2::Request) {
        let mut frame = [0; MAX_FRAME];
        let len = v2::encode_request(3, query, &mut frame).expect("request");
        // EP1 receives at most sixteen four-byte USB MIDI events, each
        // carrying three SysEx bytes. Include the terminating F7 in this bound.
        assert!(len.div_ceil(3) <= 16);
        for chunk in frame[..len].chunks(3) {
            let mut packet = [0; 4];
            packet[0] = if chunk.last() == Some(&0xf7) {
                4 + u8::try_from(chunk.len()).expect("MIDI bytes")
            } else {
                4
            };
            packet[1..=chunk.len()].copy_from_slice(chunk);
            target.receive(packet, current, 9);
        }
    }

    #[test]
    fn catalog_names_cover_signal_and_message_ports_in_order() {
        for node in &BINDINGS {
            assert_eq!(node.names.len(), node.inlets.len() + node.outlets.len());
            if node.kind == "channel" {
                assert_eq!(node.names, ["events", "out", "aux", "feedback"]);
            }
        }
    }

    fn query(target: &mut Responder, snapshot: Snapshot, request: u32) {
        let mut frame = [0; MAX_FRAME];
        let len = encode(request, Message::Query, &mut frame).expect("query");
        for chunk in frame[..len].chunks(3) {
            let mut packet = [0; 4];
            packet[0] = if chunk.last() == Some(&0xf7) {
                4 + u8::try_from(chunk.len()).expect("three MIDI bytes")
            } else {
                4
            };
            packet[1..=chunk.len()].copy_from_slice(chunk);
            target.receive(packet, snapshot, 7);
            target.receive([15, 0xf8, 0, 0], snapshot, 7);
        }
    }

    fn drain(target: &mut Responder) -> Vec<Vec<u8>> {
        let mut records = Vec::new();
        let mut frame = Vec::new();
        let mut packets = [[0; 4]; 2];
        while target.pending() {
            let mut count = 0;
            assert_eq!(
                target.send_with(&mut packets, |events| {
                    count = events.len();
                    0
                }),
                0
            );
            assert_ne!(count, 0);
            let first = packets[0];
            assert_eq!(
                target.send_with(&mut packets, |events| {
                    assert_eq!(events.len(), count);
                    assert_eq!(events[0], first, "a busy endpoint retains its prefix");
                    1 // Exercise partial acceptance even with two offered.
                }),
                1
            );
            let len = match first[0] {
                4 | 7 => 3,
                5 => 1,
                6 => 2,
                _ => panic!("SysEx packet"),
            };
            frame.extend_from_slice(&first[1..=len]);
            if frame.last() == Some(&0xf7) {
                records.push(core::mem::take(&mut frame));
            } else {
                assert!(target.frame_open());
            }
        }
        assert!(frame.is_empty());
        records
    }

    #[test]
    fn bank_sysex_survives_midi_clock_and_partial_usb_writes() {
        use wavegraph_remote::bank::{self, Record};
        let mut target = Responder::new();
        let mut wire = [0; MAX_FRAME];
        let bytes = [0x81; bank::CHUNK];
        let len = bank::encode(
            42,
            Record::Data {
                offset: 0x180,
                bytes: &bytes,
            },
            &mut wire,
        )
        .expect("bank frame");
        for chunk in wire[..len].chunks(3) {
            let mut packet = [0; 4];
            packet[0] = if chunk.last() == Some(&0xf7) {
                4u8.saturating_add(u8::try_from(chunk.len()).expect("packet"))
            } else {
                4
            };
            packet[1..=chunk.len()].copy_from_slice(chunk);
            target.receive_with_bank(
                packet,
                Snapshot::default(),
                1,
                |_| false,
                |id, msg, out| {
                    assert_eq!(
                        msg,
                        Record::Data {
                            offset: 0x180,
                            bytes: &bytes
                        }
                    );
                    bank::encode(id, Record::Ack(0x1c8), out).expect("bank ack")
                },
            );
            target.receive([15, 0xf8, 0, 0], Snapshot::default(), 1);
        }
        let records = drain(&mut target);
        assert_eq!(records.len(), 1);
        assert_eq!(
            bank::decode(&records[0], &mut [0; MAX_PAYLOAD]),
            Ok((42, Record::Ack(0x1c8)))
        );
    }

    #[test]
    fn captures_one_applied_graph_across_fragmented_transfers() {
        let mut target = Responder::new();
        let mut current = snapshot();
        query(&mut target, current, 42);
        let mut changed = Navigation::INITIAL.rack;
        assert!(changed.replace(Channel::One, Part::Hoover));
        current.publish(&changed, true, 512);
        let mut code = Vec::new();
        let mut nodes = Vec::new();
        let records = drain(&mut target);
        for (i, record) in records.iter().enumerate() {
            let mut scratch = [0; MAX_PAYLOAD];
            let (request, message) = decode(record, &mut scratch).expect("response");
            assert_eq!(request, 42);
            match message {
                Message::Begin { meta, outputs } => {
                    assert_eq!(i, 0);
                    assert_eq!(meta.session, 7);
                    assert_eq!(meta.first_frame, 256);
                    assert_eq!(meta.revision, 1);
                    assert_eq!(meta.nodes, 9);
                    assert_eq!(outputs, &[19, 20]);
                }
                Message::Node(node) => nodes.push((node.id, node.alias.to_owned())),
                Message::Code { offset, bytes } => {
                    assert_eq!(usize::from(offset), code.len());
                    code.extend_from_slice(bytes);
                }
                Message::End => assert_eq!(i + 1, records.len()),
                _ => panic!("snapshot record"),
            }
        }
        assert_eq!(code, routing(false).code);
        assert_eq!(nodes.len(), NODES);
        assert_ne!(nodes[0].1, "hoover");
        query(&mut target, current, 43);
        let records = drain(&mut target);
        let mut scratch = [0; MAX_PAYLOAD];
        let (_, Message::Begin { meta, outputs }) =
            decode(&records[0], &mut scratch).expect("new snapshot")
        else {
            panic!("snapshot begins with metadata")
        };
        assert_eq!(outputs, &[21, 22]);
        assert_eq!((meta.revision, meta.first_frame), (2, 512));
    }

    #[test]
    fn host_client_walks_both_routes_from_the_real_nine_process_catalog() {
        use crate::{
            inserts::ChannelInserts,
            instrument::{
                AudioProcess, DRY_HEADROOM, FxMixer, FxNode, Master, Node, Programs, RoutedEvents,
            },
            sequencer::DrumKits,
        };
        use core::time::Duration;
        use std::{collections::VecDeque, io};
        use wavegraph_fx::{ChannelMixer, Delay, Reverb};
        use wavegraph_remote::{Client, PortKind, Transport};

        struct Loopback {
            responder: Responder,
            snapshot: Snapshot,
            received: VecDeque<Vec<u8>>,
        }
        impl Transport for Loopback {
            fn send(&mut self, message: &[u8]) -> io::Result<()> {
                // Use the actual client request bytes, through USB-MIDI packet
                // framing and the firmware's bounded receive state machine.
                for chunk in message.chunks(3) {
                    let mut packet = [0; 4];
                    packet[0] = if chunk.last() == Some(&0xf7) {
                        match chunk.len() {
                            1 => 5,
                            2 => 6,
                            _ => 7,
                        }
                    } else {
                        4
                    };
                    packet[1..=chunk.len()].copy_from_slice(chunk);
                    self.responder.receive(packet, self.snapshot, 9);
                }
                self.received.extend(drain(&mut self.responder));
                Ok(())
            }

            fn receive(&mut self, _: Duration) -> io::Result<Vec<u8>> {
                self.received
                    .pop_front()
                    .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "no loopback response"))
            }
        }

        let rate = (44_100, 1);
        let kernels = crate::simd::Kernels::detect();
        let tuning = wavegraph_monosynth::Tuning::new(rate.0, rate.1).expect("sample clock");
        let organ = crate::organ::instrument(rate.0, rate.1);
        let drums = DrumKits::new(rate);
        let mut leads = [(); 4].map(|_| crate::instrument::Lead::new(rate.0).expect("audio clock"));
        let [one, two, three, four] = &mut leads
            .each_mut()
            .map(|lead| Node::new(&tuning, &organ, &drums, 44_100.0, kernels, lead));
        let mut mixer = FxMixer(
            ChannelMixer::new()
                .with_boost()
                .with_dry_headroom(DRY_HEADROOM),
        );
        let mut echo = vec![0; crate::bass::space::echo_samples(rate.0)];
        let mut plate = vec![0.0; crate::bass::space::plate_samples(rate.0)];
        let mut master = Master::new(rate.0, &mut echo, &mut plate, kernels);
        let mut tank = [0; wavegraph_fx::REVERB_SAMPLES];
        let mut reverb = FxNode(Reverb::new(&mut tank));
        let mut line = vec![0; 44_118];
        let mut delay = FxNode(Delay::new(&mut line, rate.0).expect("delay sample clock"));
        let mut inserts = ChannelInserts::new(rate.0, kernels);
        let mut nodes: [&mut AudioProcess<'_>; NODES] = [
            one,
            two,
            three,
            four,
            &mut mixer,
            &mut reverb,
            &mut delay,
            &mut inserts,
            &mut master,
        ];
        let encode = |port: &wavegraph_dsp::Port| u8::from(*port == wavegraph_dsp::Port::Message);
        for (binding, node) in BINDINGS.iter().zip(&nodes) {
            assert_eq!(
                binding.inlets,
                node.inlets().iter().map(encode).collect::<Vec<_>>()
            );
            assert_eq!(
                binding.outlets,
                node.outlets().iter().map(encode).collect::<Vec<_>>()
            );
        }
        let programs = Programs::decode().expect("built-in routing");
        let mut events = [const { RoutedEvents::new() }; CHANNELS];
        let mut instrument = programs
            .bind(&mut nodes, &mut events, rate, kernels)
            .expect("actual native ports match the program");
        let mut applied = Snapshot::default();
        for (half_gain, first_frame) in [(false, 256), (true, 512)] {
            instrument.set_half_gain(half_gain).expect("apply route");
            applied.publish(&Navigation::INITIAL.rack, half_gain, first_frame);
            let mut client = Client::new(Loopback {
                responder: Responder::new(),
                snapshot: applied,
                received: VecDeque::new(),
            });
            let graph = client.graph_v1(Duration::from_secs(1)).expect("live graph");
            assert_eq!(graph.session, 9);
            assert_eq!(graph.first_frame, first_frame);
            assert_eq!(graph.program, routing(half_gain).code);
            assert_eq!(
                graph
                    .nodes
                    .iter()
                    .map(|node| node.alias.as_str())
                    .collect::<Vec<_>>(),
                [
                    "tb303_1", "tb303_2", "tr808_1", "tr909_1", "mixer", "reverb", "delay",
                    "inserts", "master"
                ]
            );
            for (i, node) in graph.nodes.iter().take(CHANNELS).enumerate() {
                assert_eq!(
                    usize::from(node.midi_channel.expect("MIDI input").index()),
                    i
                );
                assert_eq!(node.inlets, [PortKind::Message.into()]);
                assert_eq!(
                    node.outlets,
                    [PortKind::Signal, PortKind::Signal, PortKind::Message].map(Into::into)
                );
            }
            let edges = graph.connections().expect("reconstructed signal graph");
            assert_eq!(edges.len(), if half_gain { 26 } else { 24 });
            let connected = |source: &str, destination: &str| {
                edges.iter().any(|edge| {
                    edge.source.to_string() == source && edge.destination.to_string() == destination
                })
            };
            for (source, destination) in [
                ("tb303_1.out0", "inserts.in0"),
                ("tb303_1.out1", "master.in3"),
                ("tb303_2.out0", "inserts.in2"),
                ("inserts.out0", "mixer.in0"),
                ("mixer.out1", "reverb.in0"),
                ("mixer.out2", "delay.in0"),
                ("reverb.out0", "master.in1"),
                ("delay.out0", "master.in2"),
                ("inserts.out4", "master.in7"),
            ] {
                assert!(connected(source, destination), "{source} to {destination}");
            }
            if half_gain {
                assert_eq!(graph.outputs, [21, 22]);
                assert!(connected("master.out0", "@gain9(64/128).in0"));
                assert!(connected("@gain9(64/128).out0", "output0"));
                assert!(connected("@gain10(64/128).out0", "output1"));
            } else {
                assert_eq!(graph.outputs, [19, 20]);
                assert!(connected("master.out0", "output0"));
                assert!(connected("master.out1", "output1"));
            }
            let timeout = Duration::from_secs(1);
            assert_eq!(
                client.hello(timeout).expect("v2 hello"),
                v2::READ | v2::WRITE | v2::WATCH | v2::WAIT
            );
            let graph = client.graph(timeout).expect("named graph");
            let first = graph.resolve("tb303.1").expect("first bass");
            let second = graph.resolve("tb303.2").expect("second bass");
            assert_eq!(first.alias, "ch1");
            assert_eq!(first.definition, second.definition);
            assert_eq!(first.track.expect("track").get(), 1);
            let named = graph.connections().expect("named routes");
            assert!(
                named
                    .iter()
                    .any(|edge| edge.to_string() == "tb303.1.out -> inserts.ch1")
            );
            assert!(
                named
                    .iter()
                    .any(|edge| edge.to_string() == "tr909.1.aux -> master.acid4")
            );
            let bass = graph.target(first).expect("bass binding");
            let descriptors = client.describe(bass, timeout).expect("describe");
            assert_eq!(descriptors.len(), wavegraph_303::DESCRIPTORS.len());
            assert!(
                client
                    .explain(bass, 18, 127, timeout)
                    .expect("external delay")
                    .is_empty()
            );
            let kit = graph
                .target(graph.resolve("tr909.1").expect("kit"))
                .expect("kit binding");
            assert_eq!(
                client.explain(kit, 75, 64, timeout).expect("linked decay"),
                [(17, 50.), (18, 50.), (19, 50.)]
            );
            let mut current = applied;
            let tracks = crate::instrument::Track::rack(Navigation::INITIAL.rack.assignments);
            let mut target = Responder::new();
            send_v2(&mut target, current, v2::Request::Get(bass, 74));
            assert!(target.reading());
            target.poll_read(&mut current, 9, 0);
            let mut probe = current.pending_probe().expect("requested read");
            probe.capture(&tracks, &instrument);
            current.accept(Some(probe), first_frame + 128);
            target.poll_read(&mut current, 9, 5);
            let reply = drain(&mut target);
            let mut scratch = [0; MAX_PAYLOAD];
            let (3, v2::Reply::Value { frame, state }) =
                v2::decode_reply(&reply[0], &mut scratch).expect("state")
            else {
                panic!("get")
            };
            assert_eq!(frame, first_frame + 128);
            assert_eq!(
                state.effective,
                tracks[0].bass.program(tracks[0].voice).cutoff_hz
            );
        }
    }

    #[test]
    fn revisions_track_assignments_and_routing_not_repeated_audio_blocks() {
        let mut current = snapshot();
        current.publish(&Navigation::INITIAL.rack, false, 384);
        assert_eq!((current.revision, current.first_frame), (1, 256));
        current.publish(&Navigation::INITIAL.rack, true, 512);
        assert_eq!((current.revision, current.first_frame), (2, 512));
        let mut rack = Navigation::INITIAL.rack;
        assert!(rack.replace(Channel::One, Part::Tr909));
        current.publish(&rack, true, 640);
        assert_eq!((current.revision, current.first_frame), (3, 640));
    }

    #[test]
    fn cold_queries_and_overlapping_queries_have_explicit_errors() {
        let mut target = Responder::new();
        query(&mut target, Snapshot::default(), 1);
        let mut scratch = [0; MAX_PAYLOAD];
        assert_eq!(
            decode(&drain(&mut target)[0], &mut scratch),
            Ok((1, Message::Error(ErrorCode::NotReady)))
        );
        query(&mut target, snapshot(), 2);
        query(&mut target, snapshot(), 3);
        let records = drain(&mut target);
        assert_eq!(
            decode(records.last().expect("error"), &mut scratch),
            Ok((3, Message::Error(ErrorCode::Busy)))
        );
    }

    #[test]
    fn reconnect_discards_an_unfinished_reply_and_parser_recovers() {
        let mut target = Responder::new();
        query(&mut target, snapshot(), 1);
        assert_eq!(target.send_with(&mut [[0; 4]; 1], |events| events.len()), 1);
        assert!(target.frame_open());
        target.reset();
        assert!(!target.pending());
        target.receive([4, 0xf0, 0x7d, b'W'], snapshot(), 7);
        target.receive([4, b'G', 1, 1], snapshot(), 7);
        for _ in 0..MAX_FRAME {
            target.receive([4, 0, 0, 0], snapshot(), 7);
        }
        target.receive([7, 0, 0, 0xf7], snapshot(), 7);
        target.receive([7, 0xf0, 0x7d, 0xf7], snapshot(), 7); // Existing log request.
        assert!(!target.pending());
        query(&mut target, snapshot(), 2);
        assert!(!drain(&mut target).is_empty());
    }

    #[test]
    fn replacing_the_first_bass_keeps_the_second_bass_address_and_legacy_queries() {
        let mut rack = Navigation::INITIAL.rack;
        assert!(rack.replace(Channel::One, Part::Organ));
        assert!(rack.replace(Channel::One, Part::Bass));
        assert!(!rack.replace(Channel::One, Part::Bass));
        let applied = Applied {
            tracks: rack.tracks(),
            half_gain: false,
        };
        for (instance_names, expected) in [
            (true, ["tb303_3", "tb303_2", "tr808_1", "tr909_1"]),
            (false, ["tb303", "tb3032", "tr808", "tr909"]),
        ] {
            for (id, expected) in expected.into_iter().enumerate() {
                let mut alias = String::new();
                let id = u8::try_from(id).expect("four channels");
                let actual = node(id, &applied, instance_names, &mut alias);
                assert_eq!(actual.alias, expected);
                assert_eq!(actual.midi_channel, Some(id));
            }
        }
    }

    #[test]
    fn midi_start_restarts_stop_is_idempotent_and_save_blocks_both() {
        assert_eq!(
            TransportCommand::decode([15, 0xfa, 0, 0]),
            Some(TransportCommand::Start)
        );
        assert_eq!(
            TransportCommand::decode([15, 0xfc, 0, 0]),
            Some(TransportCommand::Stop)
        );
        assert_eq!(TransportCommand::decode([15, 0xfb, 0, 0]), None);
        assert_eq!(TransportCommand::decode([31, 0xfa, 0, 0]), None);
        let mut seq = Sequencer::INITIAL;
        TransportCommand::Start.apply(&mut seq);
        assert!(seq.transport.playing());
        let first = seq.transport;
        TransportCommand::Start.apply(&mut seq);
        assert!(seq.transport.playing());
        assert!(!seq.transport.same_run(first));
        seq.page = Some(SeqPage::Record);
        TransportCommand::Stop.apply(&mut seq);
        assert!(!seq.transport.playing());
        assert_eq!(seq.page, Some(SeqPage::Pattern));
        let stopped = seq;
        TransportCommand::Stop.apply(&mut seq);
        assert_eq!(seq, stopped);
        seq.save = SaveStatus::Saving;
        let saving = seq;
        TransportCommand::Start.apply(&mut seq);
        TransportCommand::Stop.apply(&mut seq);
        assert_eq!(seq, saving);
    }

    #[test]
    fn transport_keeps_the_latest_intent_until_its_owner_takes_it() {
        let mut inbox = TransportInbox::default();
        inbox.receive(TransportCommand::Start);
        assert_eq!(inbox.take(), None);
        inbox.connect(Some(7));
        for _ in 0..128 {
            inbox.receive(TransportCommand::Start);
        }
        inbox.receive(TransportCommand::Stop);
        inbox.connect(Some(7));
        assert_eq!(inbox.take(), Some(TransportCommand::Stop));
        assert_eq!(inbox.take(), None);
        inbox.receive(TransportCommand::Start);
        inbox.connect(Some(8));
        assert_eq!(inbox.take(), None);
        inbox.receive(TransportCommand::Start);
        inbox.connect(None);
        assert_eq!(inbox.take(), None);
    }
}
