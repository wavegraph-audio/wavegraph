//! Exercise the client over real v2 SysEx records, including partial transfers.
#![cfg(feature = "std")]

extern crate alloc;

use core::time::Duration;
use std::io;
use wavegraph_remote::{
    Channel, Client, Direction, Endpoint, Graph, Operation, PortKind, Transport,
    protocol::{MAX_FRAME, MAX_PAYLOAD},
    v2::{self, Reply, Request, Target},
};

struct Peer<'a> {
    records: alloc::vec::IntoIter<Reply<'a>>,
    request: Option<u32>,
}

impl Transport for Peer<'_> {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        let (id, request) = v2::decode_request(bytes, &mut [0; MAX_PAYLOAD])
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        assert_eq!(request, Request::Graph);
        assert_eq!(self.request.replace(id), None, "unexpected v1 fallback");
        Ok(())
    }

    fn receive(&mut self, _: Duration) -> io::Result<Vec<u8>> {
        let reply = self.records.next().ok_or(io::ErrorKind::TimedOut)?;
        let id = self.request.ok_or(io::ErrorKind::InvalidInput)?;
        let mut frame = [0; MAX_FRAME];
        let len = v2::encode_reply(id, reply, &mut frame)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        Ok(frame[..len].to_vec())
    }
}

fn query(records: Vec<Reply<'_>>) -> io::Result<Graph> {
    Client::new(Peer {
        records: records.into_iter(),
        request: None,
    })
    .graph(Duration::from_secs(1))
}

fn records() -> Vec<Reply<'static>> {
    let signal = |name| Reply::Port {
        signal: true,
        name: Some(name),
    };
    let message = Reply::Port {
        signal: false,
        name: None,
    };
    vec![
        Reply::Begin {
            session: 3,
            revision: 7,
            first_frame: 1024,
            nodes: 2,
            code_len: 14,
            outputs: &[2, 3],
        },
        Reply::Node {
            id: 0,
            generation: 11,
            channel: Some(3),
            serial: Some(1),
            track: Some(4),
            definition: Some(0),
            inputs: 1,
            outputs: 2,
            kind: "tr909",
        },
        Reply::Alias("rack.drums"),
        message,
        signal("out"),
        signal("kick"),
        Reply::Node {
            id: 1,
            generation: 1,
            channel: None,
            serial: None,
            track: None,
            definition: None,
            inputs: 3,
            outputs: 1,
            kind: "strip4",
        },
        Reply::Alias("strip1"),
        message,
        signal("in"),
        signal("key"),
        signal("out"),
        // Split the first native call between two records.
        Reply::Code(0, &[1, 1, 0]),
        Reply::Code(3, &[0, 2, 1, 1, 2, 1, 0, 1, 3, 2, 0]),
        Reply::End,
    ]
}

#[test]
fn graph_preserves_assignment_and_public_ports_across_records() {
    let graph = query(records()).expect("v2 graph");
    let kit = graph.resolve("tr909.1").expect("instrument");
    assert_eq!(graph.node("rack.drums"), Some(kit));
    assert_eq!(kit.midi_channel, Channel::new(4).ok());
    assert_eq!(kit.track.map(|t| t.get()), Some(4));
    assert_eq!(kit.definition, Some(0));
    assert_eq!(kit.inlets[0].kind, PortKind::Message);
    assert_eq!(kit.inlets[0].name, None);
    assert_eq!(
        graph.target(kit).expect("current binding"),
        Target {
            session: 3,
            revision: 7,
            node: 0,
            generation: 11,
        }
    );
    assert!(graph.clone().target(kit).is_err());

    let edges = graph.connections().expect("wired");
    assert_eq!(edges[0].to_string(), "tr909.1.out -> strip1.in");
    assert_eq!(edges[1].to_string(), "tr909.1.kick -> strip1.key");
    assert_eq!(
        edges[1].destination,
        Endpoint::Native {
            node: &graph.nodes[1],
            direction: Direction::Inlet,
            index: 2,
        }
    );
    assert_eq!(
        edges[2].destination,
        Endpoint::Operation {
            instruction: 2,
            operation: Operation::Mix,
            direction: Direction::Inlet,
            index: 0,
        }
    );
    assert_eq!(edges[5].to_string(), "@mix2.out0 -> output1");
}

#[test]
fn a_full_byte_of_object_ids_needs_a_wider_node_count() {
    let mut program = vec![1];
    let aliases = (0..=u8::MAX)
        .map(|id| {
            program.extend([1, id, 0, 1]);
            format!("voice{id}")
        })
        .collect::<Vec<_>>();
    let mut replies = vec![Reply::Begin {
        session: 1,
        revision: 1,
        first_frame: 0,
        nodes: 256,
        code_len: u16::try_from(program.len()).expect("small program"),
        outputs: &[255],
    }];
    for (id, alias) in (0..=u8::MAX).zip(&aliases) {
        replies.extend([
            Reply::Node {
                id,
                generation: 1,
                channel: None,
                serial: None,
                track: None,
                definition: None,
                inputs: 0,
                outputs: 1,
                kind: "voice",
            },
            Reply::Alias(alias),
            Reply::Port {
                signal: true,
                name: Some("out"),
            },
        ]);
    }
    for (offset, byte) in (0u16..).zip(program.chunks(1)) {
        replies.push(Reply::Code(offset, byte));
    }
    replies.push(Reply::End);
    let graph = query(replies).expect("256 native objects");
    assert_eq!(graph.nodes.len(), 256);
    let edges = graph.connections().expect("last signal bus");
    assert_eq!(edges[0].to_string(), "voice255.out -> output0");
}

#[test]
fn interrupted_transfers_never_publish_a_partial_graph() {
    let mut complete = records();
    while complete.pop().is_some() {
        let error = query(complete.clone()).expect_err("interrupted");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(
            error
                .to_string()
                .ends_with(&format!("(graph records received: {})", complete.len()))
        );
    }
}

#[test]
fn misplaced_and_conflicting_records_are_rejected() {
    for (a, b) in [(0, 1), (2, 3), (5, 6), (10, 12), (12, 13), (13, 14)] {
        let mut replies = records();
        replies.swap(a, b);
        assert_eq!(
            query(replies).expect_err("out of order").kind(),
            io::ErrorKind::InvalidData,
            "swapped {a} and {b}",
        );
    }
    for (index, record) in [
        (
            5,
            Reply::Port {
                signal: true,
                name: Some("out"),
            },
        ),
        (7, Reply::Alias("rack.drums")),
        (12, Reply::Code(0, &[1, 1, 12])),
        (13, Reply::Code(2, &[0, 2])),
        (13, Reply::Code(3, &[0; 12])), // One byte past the advertised program.
    ] {
        let mut replies = records();
        replies[index] = record;
        assert_eq!(
            query(replies).expect_err("conflicting record").kind(),
            io::ErrorKind::InvalidData,
            "at {index}",
        );
    }
}
