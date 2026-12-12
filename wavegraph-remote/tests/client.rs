//! Client, MIDI validation and signal-graph reconstruction tests.
#![cfg(feature = "std")]

extern crate alloc;

use alloc::collections::VecDeque;
use core::{num::NonZeroU32, time::Duration};
use std::io;
use wavegraph_core::InstrumentId;
use wavegraph_remote::{
    Channel, Client, Direction, Endpoint, Graph, MidiCommand, Node, Operation, PortKind, Transport,
    protocol::{self, ErrorCode, MAX_FRAME, Message, NodeRef, SnapshotMeta},
};

const PROGRAM: [u8; 8] = [1, 1, 0, 0, 1, 2, 0, 64];

#[derive(Clone, Copy, Debug, Default)]
enum Fault {
    #[default]
    None,
    MissingEnd,
    DuplicateNode,
    MissingCode,
    ReorderedCode,
    InvalidGraph,
    Unsupported,
    Busy,
    ForeignInvalid,
    LegacyEndpoint,
}

#[derive(Debug, Default)]
struct Peer {
    sent: Vec<Vec<u8>>,
    replies: VecDeque<Vec<u8>>,
    fault: Fault,
}

fn frame(request: u32, message: Message<'_>) -> Vec<u8> {
    let mut bytes = [0; MAX_FRAME];
    let len = protocol::encode(request, message, &mut bytes).expect("fixture record");
    bytes[..len].to_vec()
}

impl Transport for Peer {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.sent.push(bytes.into());
        if !protocol::is_remote(bytes) {
            return Ok(());
        }
        let Some((
            request,
            mode @ (protocol::GraphRequest::Instances | protocol::GraphRequest::Aliases),
        )) = protocol::snapshot_request(bytes)
        else {
            return Err(io::Error::other("unexpected request"));
        };
        if matches!(self.fault, Fault::LegacyEndpoint) && mode == protocol::GraphRequest::Instances
        {
            self.replies
                .push_back(frame(request, Message::Error(ErrorCode::Unsupported)));
            return Ok(());
        }
        let mut code = PROGRAM;
        if matches!(self.fault, Fault::InvalidGraph) {
            code[6] = 255;
        }
        let push =
            |queue: &mut VecDeque<Vec<u8>>, message| queue.push_back(frame(request, message));
        if matches!(self.fault, Fault::Unsupported | Fault::Busy) {
            push(
                &mut self.replies,
                Message::Error(if matches!(self.fault, Fault::Busy) {
                    ErrorCode::Busy
                } else {
                    ErrorCode::Unsupported
                }),
            );
            return Ok(());
        }
        self.replies.push_back(vec![0x90, 60, 100]);
        self.replies
            .push_back(frame(request.wrapping_sub(1), Message::End));
        if matches!(self.fault, Fault::ForeignInvalid) {
            let mut other = frame(request.wrapping_sub(1), Message::Query);
            other[4] = 99;
            other[5] = 99;
            self.replies.push_back(other);
        }
        push(
            &mut self.replies,
            Message::Begin {
                meta: SnapshotMeta {
                    session: 7,
                    revision: 3,
                    first_frame: 1024,
                    nodes: 1,
                    code_len: 8,
                },
                outputs: &[1],
            },
        );
        let node = Message::Node(NodeRef {
            id: 0,
            generation: 8,
            alias: if mode == protocol::GraphRequest::Instances {
                "tb303_1"
            } else {
                "tb303"
            },
            kind: "wavegraph-303",
            midi_channel: Some(2),
            inlets: &[1],
            outlets: &[0, 1],
        });
        push(&mut self.replies, node);
        if matches!(self.fault, Fault::DuplicateNode) {
            push(&mut self.replies, node);
        }
        if !matches!(self.fault, Fault::MissingCode) {
            push(
                &mut self.replies,
                Message::Code {
                    offset: if matches!(self.fault, Fault::ReorderedCode) {
                        1
                    } else {
                        0
                    },
                    bytes: &code[..4],
                },
            );
            push(
                &mut self.replies,
                Message::Code {
                    offset: 4,
                    bytes: &code[4..],
                },
            );
        }
        if !matches!(self.fault, Fault::MissingEnd) {
            push(&mut self.replies, Message::End);
        }
        Ok(())
    }

    fn receive(&mut self, _: Duration) -> io::Result<Vec<u8>> {
        self.replies
            .pop_front()
            .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))
    }
}

#[test]
fn coherent_snapshot_ignores_unrelated_midi_and_preserves_real_gain_route() {
    let mut client = Client::new(Peer::default());
    let graph = client
        .graph_v1(Duration::from_secs(1))
        .expect("complete snapshot");
    assert_eq!(
        (graph.session, graph.revision, graph.first_frame),
        (7, 3, 1024)
    );
    assert_eq!(graph.program, PROGRAM);
    assert_eq!(
        graph
            .node("tb303_1")
            .expect("alias")
            .midi_channel
            .expect("channel")
            .number(),
        3
    );
    assert_eq!(graph.node("tb303_1").expect("alias").generation, 8);
    let edges = graph.connections().expect("validated program");
    assert_eq!(edges.len(), 2);
    assert_eq!(graph.resolve("tb303.1"), None);
    assert_eq!(edges[0].source.to_string(), "tb303_1.out0");
    assert_eq!(
        edges[0].destination,
        Endpoint::Operation {
            instruction: 1,
            operation: Operation::Gain(64),
            direction: Direction::Inlet,
            index: 0,
        }
    );
    assert_eq!(edges[1].destination, Endpoint::Output(0));
    assert_eq!(edges[1].to_string(), "@gain1(64/128).out0 -> output0");
}

#[test]
fn legacy_endpoint_retries_original_query_and_receives_alphanumeric_names() {
    let mut client = Client::new(Peer {
        fault: Fault::LegacyEndpoint,
        ..Peer::default()
    });
    let graph = client
        .graph_v1(Duration::from_secs(1))
        .expect("legacy snapshot");
    assert!(graph.node("tb303").is_some());
    let mut sent = client.into_transport().sent.into_iter();
    let extension = sent.next().expect("extended query");
    let fallback = sent.next().expect("legacy retry");
    let first = protocol::request_id(&extension).expect("framed extension");
    assert_eq!(extension, protocol::query_instances(first));
    assert_eq!(fallback, frame(first.wrapping_add(1), Message::Query));
    assert!(sent.next().is_none());
}

#[test]
fn malformed_incomplete_or_out_of_order_snapshots_fail_atomically() {
    for fault in [
        Fault::MissingEnd,
        Fault::DuplicateNode,
        Fault::MissingCode,
        Fault::ReorderedCode,
        Fault::InvalidGraph,
    ] {
        let mut client = Client::new(Peer {
            fault,
            ..Peer::default()
        });
        let error = client
            .graph_v1(Duration::from_secs(1))
            .expect_err("invalid snapshot");
        assert!(matches!(
            error.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::InvalidData
        ));
        let mut peer = client.into_transport();
        peer.fault = Fault::None;
        // Old queued records must not contaminate the next client/query.
        assert!(Client::new(peer).graph_v1(Duration::from_secs(1)).is_ok());
    }
}

#[test]
fn target_rejections_and_foreign_invalid_replies_are_distinct() {
    for (fault, expected) in [
        (Fault::Busy, io::ErrorKind::WouldBlock),
        (Fault::Unsupported, io::ErrorKind::Unsupported),
    ] {
        let mut client = Client::new(Peer {
            fault,
            ..Peer::default()
        });
        assert_eq!(
            client
                .graph_v1(Duration::from_secs(1))
                .expect_err("target error")
                .kind(),
            expected
        );
    }
    let mut client = Client::new(Peer {
        fault: Fault::ForeignInvalid,
        ..Peer::default()
    });
    assert!(client.graph_v1(Duration::from_secs(1)).is_ok());
}

#[test]
fn invalid_timeout_sends_nothing() {
    let mut client = Client::new(Peer::default());
    for timeout in [Duration::ZERO, Duration::MAX] {
        assert_eq!(
            client
                .graph_v1(timeout)
                .expect_err("invalid timeout")
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            client.graph(timeout).expect_err("invalid timeout").kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert!(client.into_transport().sent.is_empty());
}

#[test]
fn midi_channels_and_data_are_validated_before_sending() {
    assert!(Channel::new(0).is_err());
    assert!(Channel::new(17).is_err());
    let mut client = Client::new(Peer::default());
    for number in 1..=16 {
        let channel = Channel::new(number).expect("channel");
        client
            .send(MidiCommand::NoteOn {
                channel,
                note: 36,
                velocity: 110,
            })
            .expect("note");
        client
            .send(MidiCommand::NoteOff { channel, note: 36 })
            .expect("release");
    }
    let channel = Channel::new(3).expect("channel");
    for command in [
        MidiCommand::NoteOn {
            channel,
            note: 128,
            velocity: 100,
        },
        MidiCommand::NoteOn {
            channel,
            note: 36,
            velocity: 0,
        },
        MidiCommand::NoteOff { channel, note: 255 },
        MidiCommand::ControlChange {
            channel,
            controller: 200,
            value: 0,
        },
        MidiCommand::ControlChange {
            channel,
            controller: 74,
            value: 128,
        },
    ] {
        assert_eq!(
            client.send(command).expect_err("invalid MIDI").kind(),
            io::ErrorKind::InvalidInput
        );
    }
    client.send(MidiCommand::Play).expect("play");
    client.send(MidiCommand::Stop).expect("stop");
    client
        .send(MidiCommand::AllNotesOff { channel })
        .expect("release channel");
    let sent = client.into_transport().sent;
    assert_eq!(sent.len(), 35);
    for (index, pair) in sent[..32].chunks(2).enumerate() {
        let index = u8::try_from(index).expect("sixteen channels");
        assert_eq!(pair[0], [0x90 | index, 36, 110]);
        assert_eq!(pair[1], [0x80 | index, 36, 64]);
    }
    assert_eq!(sent[32], [0xfa]);
    assert_eq!(sent[33], [0xfc]);
    assert_eq!(sent[34], [0xb2, 123, 0]);
}

fn wired_graph() -> Graph {
    Graph {
        session: 0,
        revision: 0,
        first_frame: 0,
        nodes: vec![
            Node {
                id: 0,
                generation: 0,
                alias: "source".into(),
                kind: "test".into(),
                instance: None,
                track: None,
                definition: None,
                midi_channel: None,
                inlets: vec![],
                outlets: vec![PortKind::Message.into(), PortKind::Signal.into()],
            },
            Node {
                id: 1,
                generation: 0,
                alias: "sink".into(),
                kind: "test".into(),
                instance: None,
                track: None,
                definition: None,
                midi_channel: None,
                inlets: vec![PortKind::Message.into(), PortKind::Signal.into()],
                outlets: vec![PortKind::Signal.into()],
            },
        ],
        program: vec![1, 1, 0, 0, 1, 1, 1, 1, 1, 0],
        outputs: vec![1],
    }
}

#[test]
fn graph_connections_use_local_port_indices_including_message_ports() {
    let mut graph = wired_graph();
    let edges = graph.connections().expect("graph");
    assert_eq!(edges[0].to_string(), "source.out1 -> sink.in1");
    graph.outputs = vec![255];
    assert!(graph.connections().is_err());
    graph.outputs = vec![1];
    graph.nodes[1].id = 0;
    assert!(graph.connections().is_err());
}

#[test]
fn scoped_aliases_and_dotted_ports_preserve_explicit_identities() {
    let mut graph = wired_graph();
    let id = InstrumentId::parse("test.1").expect("canonical ID");
    graph.nodes[0].alias = "rack.source".into();
    graph.nodes[0].instance = Some(id.map_kind(str::to_owned));
    graph.nodes[0].outlets[1].name = Some("audio.left".into());
    // Even an exact legacy spelling remains a separate node.
    graph.nodes[1].alias = "test_1".into();
    graph.nodes[1].inlets[1].name = Some("key".into());
    let edges = graph.connections().expect("named graph");
    let cable = edges[0];
    assert_eq!(cable.source.node(), graph.by_instance(id));
    assert_eq!(cable.source.node(), graph.resolve("test.1"));
    assert_eq!(cable.source.node(), graph.resolve("rack.source"));
    assert_eq!(cable.source.port(), Some(&graph.nodes[0].outlets[1]));
    assert_eq!(graph.nodes[0].scoped_alias(), ("rack", "source"));
    assert_eq!(cable.destination.node(), graph.resolve("test_1"));
    assert_eq!(cable.to_string(), "test.1.audio.left -> test_1.key");
    for absent in ["rack_source", "source", "test.01", "test.0", "test.2"] {
        assert_eq!(graph.resolve(absent), None);
    }
    graph.nodes[0].instance = None;
    assert_eq!(graph.resolve("test.1"), None);
    let edges = graph.connections().expect("unbound graph");
    assert_eq!(
        edges[0].to_string(),
        "[rack.source].audio.left -> test_1.key"
    );
}

#[test]
fn conflicting_assignments_and_invalid_names_invalidate_the_snapshot() {
    let mut graph = wired_graph();
    for node in &mut graph.nodes {
        node.midi_channel = Channel::new(3).ok();
        node.definition = Some(0);
        node.instance = InstrumentId::parse("test.1").map(|id| id.map_kind(str::to_owned));
    }
    assert!(graph.connections().is_err());
    graph.nodes[1].instance = InstrumentId::parse("other.2").map(|id| id.map_kind(str::to_owned));
    assert!(graph.connections().is_err());
    graph.nodes[1].instance = InstrumentId::parse("test.2").map(|id| id.map_kind(str::to_owned));
    assert!(graph.connections().is_ok());
    graph.nodes[0].track = NonZeroU32::new(2);
    graph.nodes[1].track = graph.nodes[0].track;
    assert!(graph.connections().is_err());
    graph.nodes[1].track = None;
    graph.nodes[0].outlets[0].name = Some("audio".into());
    graph.nodes[0].outlets[1].name = Some("audio".into());
    assert!(graph.connections().is_err());
    graph.nodes[0].outlets[1].name = Some("audio.1".into());
    assert!(graph.connections().is_err());
    graph.nodes[0].outlets[1].name = Some("audio.left".into());
    assert!(graph.connections().is_ok());
    graph.nodes[0].alias = "test.1".into();
    assert!(graph.connections().is_err());
}
