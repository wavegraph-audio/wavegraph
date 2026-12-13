//! Check discovery against an instrument unknown to the remote crate.
#![cfg(feature = "std")]

extern crate alloc;

use alloc::collections::VecDeque;
use core::time::Duration;
use std::io;
use wavegraph_core::parameter::{Descriptor, ParameterOwner, State};
use wavegraph_remote::{
    Client, Transport, discovery,
    protocol::{MAX_FRAME, MAX_PAYLOAD},
    v2::{self, Error, READ, Reply, Request, Target, WATCH, WRITE},
};

const WAIT: Duration = Duration::from_secs(1);
const TARGET: Target = Target {
    session: 7,
    revision: 1,
    node: 0,
    generation: 5,
};
const OPS: u8 = READ | WRITE | WATCH;
const KNOBS: &[Descriptor] = &[
    Descriptor {
        choices: &["off", "slow", "fast"],
        max: 2.,
        ccs: &[19, 75],
        from_midi: |v| f32::from(v / 43),
        ..Descriptor::controller::<19>("speed", "Speed")
    },
    Descriptor {
        writable: false,
        ccs: &[20, 75],
        ..Descriptor::controller::<20>("level", "Level")
    },
];

#[derive(Default)]
struct Peer {
    replies: VecDeque<Reply<'static>>,
    calls: Vec<Request>,
    request: u32,
}

impl Peer {
    fn records(&mut self, request: Request) {
        for i in 0.. {
            let r = discovery::record(request, KNOBS, OPS, i);
            self.replies.push_back(r);
            if matches!(r, Reply::End | Reply::Error(_)) {
                return;
            }
        }
    }

    fn rack(&mut self, revision: u32) {
        self.replies.push_back(Reply::Begin {
            session: 7,
            revision,
            first_frame: 0,
            nodes: 2,
            code_len: 9,
            outputs: &[0, 1],
        });
        for (id, alias) in [(0, "lead"), (1, "pad")] {
            self.replies.extend([
                Reply::Node {
                    id,
                    generation: 5,
                    channel: Some(0),
                    serial: Some(u32::from(id) + 1),
                    track: None,
                    definition: Some(0),
                    inputs: 0,
                    outputs: 1,
                    kind: "custom",
                },
                Reply::Alias(alias),
                Reply::Port {
                    signal: true,
                    name: Some("out"),
                },
            ]);
        }
        self.replies
            .extend([Reply::Code(0, &[1, 1, 0, 0, 1, 1, 1, 0, 1]), Reply::End]);
    }
}

impl Transport for Peer {
    fn send(&mut self, message: &[u8]) -> io::Result<()> {
        let (request, query) = v2::decode_request(message, &mut [0; MAX_PAYLOAD])
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        self.request = request;
        self.calls.push(query);
        Ok(())
    }

    fn receive(&mut self, _: Duration) -> io::Result<Vec<u8>> {
        let reply = self.replies.pop_front().ok_or(io::ErrorKind::TimedOut)?;
        let mut bytes = [0; MAX_FRAME];
        let n = v2::encode_reply(self.request, reply, &mut bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(bytes[..n].to_vec())
    }
}

#[test]
fn parameter_access_is_shared_by_reads_watches_and_edits() {
    const FIXED: &[Descriptor] = &[Descriptor {
        watchable: false,
        ..Descriptor::controller::<19>("speed", "Speed")
    }];
    let wait = Request::Wait(
        TARGET,
        19,
        v2::Watch {
            state: State::program(0.),
            wait_ms: 1,
        },
    );
    assert_eq!(
        discovery::validate_parameter(Request::Get(TARGET, 19), FIXED),
        Ok(())
    );
    for request in [wait, Request::Watch(TARGET, 19, 0)] {
        assert_eq!(
            discovery::validate_parameter(request, FIXED),
            Err(Error::Unsupported)
        );
        assert_eq!(discovery::validate_parameter(request, KNOBS), Ok(()));
    }
    let edit = |id, value| discovery::validate_parameter(Request::Set(TARGET, id, value), KNOBS);
    assert_eq!(edit(19, 2.), Ok(()));
    assert_eq!(edit(19, 1.5), Err(Error::Invalid));
    assert_eq!(edit(19, 3.), Err(Error::Invalid));
    assert_eq!(edit(20, 1.), Err(Error::Unsupported));
    assert_eq!(edit(21, 1.), Err(Error::Invalid));
}

#[test]
fn share_definitions_only_within_a_graph_revision() -> io::Result<()> {
    let mut peer = Peer::default();
    peer.rack(1);
    peer.records(Request::Describe(TARGET));
    peer.rack(1);
    peer.rack(2);
    peer.records(Request::Describe(TARGET));
    let mut client = Client::new(peer);
    let rack = client.graph(WAIT)?;
    let first = rack.target(&rack.nodes[0])?;
    let second = rack.target(&rack.nodes[1])?;
    assert_eq!(first, TARGET);
    let controls = client.describe(first, WAIT)?;
    assert_eq!(controls[0].choices, ["off", "slow", "fast"]);
    assert!(!controls[0].accepts(0.5));
    assert!(!controls[0].accepts(f32::NAN));
    assert_eq!(controls[1].operations, READ | WATCH);
    assert_eq!(client.describe(second, WAIT)?, controls);
    let again = client.graph(WAIT)?;
    assert!(again.target(&rack.nodes[0]).is_err());
    assert_eq!(client.describe(first, WAIT)?, controls);
    let next = client.graph(WAIT)?;
    let fresh = next.target(&next.nodes[0])?;
    assert_eq!(client.describe(fresh, WAIT)?, controls);
    assert_eq!(
        client.into_transport().calls,
        [
            Request::Graph,
            Request::Describe(first),
            Request::Graph,
            Request::Graph,
            Request::Describe(fresh)
        ]
    );
    Ok(())
}

#[test]
fn an_incomplete_description_does_not_poison_the_cache() -> io::Result<()> {
    let mut peer = Peer::default();
    peer.rack(1);
    peer.replies.extend([Reply::Count(1), Reply::End]);
    peer.records(Request::Describe(TARGET));
    let mut client = Client::new(peer);
    client.graph(WAIT)?;
    assert_eq!(
        client
            .describe(TARGET, WAIT)
            .expect_err("missing record")
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(client.describe(TARGET, WAIT)?.len(), 2);
    Ok(())
}

#[test]
fn linked_mapping_can_be_previewed_without_editing() -> io::Result<()> {
    let mut peer = Peer::default();
    let query = Request::Explain(TARGET, 75, 64);
    peer.records(query);
    let mut client = Client::new(peer);
    assert_eq!(client.explain(TARGET, 75, 64, WAIT)?, [(19, 1.), (20, 64.)]);
    assert_eq!(client.into_transport().calls, [query]);
    assert!(matches!(
        discovery::find(KNOBS, 20, WRITE),
        Err(Error::Unsupported)
    ));
    Ok(())
}

#[test]
fn midi_explanation_counts_only_the_records_it_emits() {
    let records = |cc| {
        let mut peer = Peer::default();
        peer.records(Request::Explain(TARGET, cc, 64));
        peer.replies
    };
    assert_eq!(
        records(20),
        [Reply::Count(1), Reply::Mapped(20, 64.), Reply::End]
    );
    assert_eq!(records(0), [Reply::Count(0), Reply::End]);
    assert_eq!(records(128), [Reply::Error(Error::Invalid)]);
}

#[test]
fn a_wait_advances_only_on_a_new_observation_with_changed_state() -> io::Result<()> {
    let mut peer = Peer::default();
    let original = State::program(1.);
    let changed = State {
        owner: ParameterOwner::Clip,
        ..original
    };
    peer.replies.extend([
        Reply::Value {
            frame: 128,
            state: original,
        },
        Reply::Unchanged,
        Reply::Value {
            frame: 256,
            state: original,
        },
        Reply::Value {
            frame: 128,
            state: changed,
        },
        Reply::Value {
            frame: 384,
            state: changed,
        },
        Reply::Error(Error::Stale),
    ]);
    let mut client = Client::new(peer);
    let mut sub = client.subscribe(TARGET, 19, WAIT)?;
    let first = sub.current;
    assert_eq!(client.wait_for_change(&mut sub, WAIT)?, None);
    for _ in 0..2 {
        assert_eq!(
            client
                .wait_for_change(&mut sub, WAIT)
                .expect_err("invalid change")
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(sub.current, first);
    }
    let next = client
        .wait_for_change(&mut sub, WAIT)?
        .expect("owner changed");
    assert_eq!(next.state, changed);
    assert_eq!(
        client
            .wait_for_change(&mut sub, Duration::from_millis(200))
            .expect_err("stale")
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(sub.current, next);
    assert!(
        client
            .wait_for_change(&mut sub, Duration::from_millis(1))
            .is_err()
    );
    let request = Request::Wait(
        TARGET,
        19,
        v2::Watch {
            state: original,
            wait_ms: 500,
        },
    );
    assert_eq!(
        client.into_transport().calls,
        [
            Request::Get(TARGET, 19),
            request,
            request,
            request,
            request,
            Request::Wait(
                TARGET,
                19,
                v2::Watch {
                    state: changed,
                    wait_ms: 100
                }
            )
        ]
    );
    Ok(())
}

#[test]
fn subscriptions_observe_ownership_and_do_not_follow_a_replacement() -> io::Result<()> {
    let mut peer = Peer::default();
    let base = State::program(1.);
    let clip = State {
        owner: ParameterOwner::Clip,
        ..base
    };
    peer.replies.extend([
        Reply::Value {
            frame: 128,
            state: base,
        },
        Reply::Unchanged,
        Reply::Value {
            frame: 256,
            state: base,
        },
        Reply::Value {
            frame: 768,
            state: clip,
        },
        Reply::Error(Error::Stale),
        Reply::Error(Error::Stale),
    ]);
    let mut client = Client::new(peer);
    let mut sub = client.subscribe(TARGET, 19, WAIT)?;
    assert_eq!(sub.current.state, base);
    assert!(client.poll(&mut sub, WAIT)?.is_none());
    assert!(client.poll(&mut sub, WAIT)?.is_none());
    assert_eq!(sub.current.frame, 256);
    assert_eq!(client.poll(&mut sub, WAIT)?.map(|o| o.state), Some(clip));
    assert_eq!(
        client.poll(&mut sub, WAIT).expect_err("stale").kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(sub.current.state, clip);
    assert!(client.set(TARGET, 19, 0., WAIT).is_err());
    assert_eq!(
        client.into_transport().calls,
        [
            Request::Get(TARGET, 19),
            Request::Watch(TARGET, 19, 128),
            Request::Watch(TARGET, 19, 128),
            Request::Watch(TARGET, 19, 256),
            Request::Watch(TARGET, 19, 768),
            Request::Set(TARGET, 19, 0.),
        ]
    );
    Ok(())
}
