extern crate alloc;

use super::*;
use alloc::collections::VecDeque;
use wavegraph_core::parameter::{Descriptor, ParameterOwner, State};
use wavegraph_remote::{
    discovery,
    protocol::{self, Message, NodeRef, SnapshotMeta},
    v2::{self, Reply, Request, Target},
};

#[derive(Default)]
struct MockTransport {
    sent: Vec<Vec<u8>>,
    replies: VecDeque<Vec<u8>>,
    graph_channels: VecDeque<u8>,
    fail_note_off: bool,
    short_poll_only: bool,
    requests: Vec<Request>,
    // Time out after N records of a request, leaving any late replies queued.
    timeouts: VecDeque<(Request, usize)>,
}

impl Transport for MockTransport {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.sent.push(bytes.to_vec());
        if self.fail_note_off && bytes.first().is_some_and(|status| status & 0xf0 == 0x80) {
            self.fail_note_off = false;
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "test send failure",
            ));
        }
        if v2::is_v2(bytes) {
            let (id, request) = v2::decode_request(bytes, &mut [0; protocol::MAX_PAYLOAD])
                .map_err(io::Error::other)?;
            self.requests.push(request);
            for mut reply in respond(request) {
                if let Reply::Hello { operations } = &mut reply
                    && self.short_poll_only
                {
                    *operations &= !v2::WAIT;
                }
                let mut frame = [0; protocol::MAX_FRAME];
                let len = v2::encode_reply(id, reply, &mut frame).map_err(io::Error::other)?;
                self.replies.push_back(frame[..len].to_vec());
            }
        } else if protocol::is_remote(bytes) {
            let (request, mode) = protocol::snapshot_request(bytes).expect("graph query");
            assert_eq!(mode, protocol::GraphRequest::Instances);
            let channel = self.graph_channels.pop_front().ok_or_else(|| {
                io::Error::new(io::ErrorKind::UnexpectedEof, "no test graph left")
            })?;
            for message in [
                Message::Begin {
                    meta: SnapshotMeta {
                        session: 1,
                        revision: 1,
                        first_frame: 0,
                        nodes: 1,
                        code_len: 5,
                    },
                    outputs: &[0],
                },
                Message::Node(NodeRef {
                    id: 0,
                    generation: 1,
                    alias: "tb303_1",
                    kind: "wavegraph-303",
                    midi_channel: Some(channel),
                    inlets: &[1],
                    outlets: &[0],
                }),
                Message::Code {
                    offset: 0,
                    bytes: &[wavegraph_core::bytecode::VERSION, 1, 0, 0, 1],
                },
                Message::End,
            ] {
                let mut frame = [0; protocol::MAX_FRAME];
                let len =
                    protocol::encode(request, message, &mut frame).map_err(io::Error::other)?;
                self.replies.push_back(frame[..len].to_vec());
            }
        }
        Ok(())
    }

    fn receive(&mut self, _: Duration) -> io::Result<Vec<u8>> {
        if let Some((request, remaining)) = self.timeouts.front_mut()
            && self.requests.last() == Some(request)
        {
            if *remaining == 0 {
                self.timeouts.pop_front();
                return Err(io::ErrorKind::TimedOut.into());
            }
            *remaining = remaining.saturating_sub(1);
        }
        self.replies
            .pop_front()
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "no test reply"))
    }
}

// A device unknown to wr, with a shared controller and a read-only parameter.
const TARGET: Target = Target {
    session: 8,
    revision: 16,
    node: 0,
    generation: 3,
};
const PARAMETERS: &[Descriptor] = &[
    Descriptor {
        id: 450,
        choices: &["round", "sharp"],
        max: 1.,
        ccs: &[75],
        from_midi: |v| f32::from(u8::from(v >= 64)),
        ..Descriptor::controller::<75>("shape", "Shape")
    },
    Descriptor {
        id: 451,
        unit: "Hz",
        writable: false,
        ccs: &[75],
        ..Descriptor::controller::<75>("pitch", "Pitch")
    },
];

fn respond(request: Request) -> Vec<Reply<'static>> {
    let operations = v2::READ | v2::WRITE | v2::WATCH;
    let state = State {
        base: 1.,
        effective: 0.,
        owner: ParameterOwner::Clip,
    };
    match request {
        Request::Hello => vec![Reply::Hello {
            operations: operations | v2::WAIT,
        }],
        Request::Graph => vec![
            Reply::Begin {
                session: TARGET.session,
                revision: TARGET.revision,
                first_frame: 4,
                nodes: 1,
                code_len: 5,
                outputs: &[0],
            },
            Reply::Node {
                id: TARGET.node,
                generation: TARGET.generation,
                channel: Some(3),
                serial: Some(7),
                track: Some(2),
                definition: Some(1),
                inputs: 1,
                outputs: 1,
                kind: "custom",
            },
            Reply::Alias("rack.acid"),
            Reply::Port {
                signal: false,
                name: None,
            },
            Reply::Port {
                signal: true,
                name: Some("audio.left"),
            },
            Reply::Code(0, &[wavegraph_core::bytecode::VERSION, 1, 0, 0, 1]),
            Reply::End,
        ],
        Request::Describe(TARGET) | Request::Explain(TARGET, _, _) => {
            let mut replies = Vec::new();
            for i in 0..10 {
                let reply = discovery::record(request, PARAMETERS, operations, i);
                replies.push(reply);
                if matches!(reply, Reply::End) {
                    break;
                }
            }
            replies
        }
        Request::Set(TARGET, 450, 1.) => vec![Reply::Queued],
        Request::Get(TARGET, 450) => vec![Reply::Value { frame: 10, state }],
        Request::Wait(TARGET, 450, cursor) if cursor.state == state => {
            vec![Reply::Value {
                frame: 12,
                state: State::program(0.),
            }]
        }
        Request::Wait(TARGET, 450, cursor) if cursor.state == State::program(0.) => {
            vec![Reply::Unchanged]
        }
        Request::Watch(TARGET, 450, 10) => vec![Reply::Value { frame: 11, state }],
        Request::Watch(TARGET, 450, 11) => vec![Reply::Value {
            frame: 12,
            state: State::program(0.),
        }],
        _ => vec![Reply::Error(v2::Error::Stale)],
    }
}

fn session(transport: MockTransport) -> io::Result<Session<MockTransport>> {
    Ok(Session {
        client: Client::new(transport),
        v1: true,
        retry_reads: false,
        interactive: false,
        channel: Channel::new(1)?,
        timeout: Duration::from_secs(1),
        held: Vec::new(),
    })
}

#[test]
fn fm1_restarts_a_timed_out_graph_once_without_mixing_snapshots() -> io::Result<()> {
    for received in [0, 3] {
        let mut session = session(MockTransport {
            timeouts: [(Request::Graph, received)].into(),
            ..Default::default()
        })?;
        session.v1 = false;
        session.retry_reads = true;
        assert_eq!(session.graph()?.nodes.len(), 1);
        let transport = session.client.into_transport();
        assert_eq!(transport.requests, [Request::Graph; 2]);
        assert_ne!(
            protocol::request_id(&transport.sent[0]),
            protocol::request_id(&transport.sent[1])
        );
        assert!(transport.replies.is_empty());
    }
    Ok(())
}

#[test]
fn timeouts_are_bounded_and_writes_are_never_repeated() -> io::Result<()> {
    let set = Request::Set(TARGET, 450, 1.);
    let mut session = session(MockTransport {
        timeouts: [(Request::Hello, 0), (Request::Hello, 0), (set, 0)].into(),
        ..Default::default()
    })?;
    session.v1 = false;
    session.retry_reads = true;
    let mut output = Vec::new();
    let input = &b"hello\nset custom.7 shape sharp\nplay\nstop\n"[..];
    session.repl_stream(input, &mut output)?;
    let transport = session.client.into_transport();
    assert!(transport.timeouts.is_empty());
    assert_eq!(
        transport.requests,
        [
            Request::Hello,
            Request::Hello,
            Request::Graph,
            Request::Describe(TARGET),
            set
        ]
    );
    assert_eq!(transport.sent[5..], [vec![0xfa], vec![0xfc]]);
    assert_eq!(String::from_utf8_lossy(&output).matches("wr:").count(), 2);
    Ok(())
}

#[test]
fn default_watch_negotiates_once_and_renews_after_a_change() -> io::Result<()> {
    let initial = v2::Watch {
        state: State {
            base: 1.,
            effective: 0.,
            owner: ParameterOwner::Clip,
        },
        wait_ms: 500,
    };
    let first = Request::Wait(TARGET, 450, initial);
    let next = Request::Wait(
        TARGET,
        450,
        v2::Watch {
            state: State::program(0.),
            ..initial
        },
    );
    let mut session = session(MockTransport::default())?;
    session.v1 = false;
    session.timeout = Duration::from_secs(2);
    session.retry_reads = true;
    let mut output = Vec::new();
    session.execute_line("watch custom.7 shape --count 3", &mut output)?;
    let text = String::from_utf8_lossy(&output);
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(text.contains("frame 10") && text.contains("frame 12"));
    let transport = session.client.into_transport();
    assert!(transport.requests.ends_with(&[
        Request::Hello,
        Request::Get(TARGET, 450),
        first,
        next
    ]));
    assert!(transport.replies.is_empty());
    Ok(())
}

#[test]
fn a_lost_wait_recovers_on_the_same_binding_within_the_read_budget() -> io::Result<()> {
    let wait = Request::Wait(
        TARGET,
        450,
        v2::Watch {
            state: State {
                base: 1.,
                effective: 0.,
                owner: ParameterOwner::Clip,
            },
            wait_ms: 250,
        },
    );
    let mut session = session(MockTransport {
        timeouts: [(wait, 0)].into(),
        ..Default::default()
    })?;
    session.v1 = false;
    session.retry_reads = true;
    let mut output = Vec::new();
    session.execute_line("watch custom.7 shape --count 3", &mut output)?;
    let text = String::from_utf8_lossy(&output);
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(text.contains("frame 10") && text.contains("frame 12"));
    let transport = session.client.into_transport();
    assert!(transport.requests.ends_with(&[
        wait,
        Request::Watch(TARGET, 450, 10),
        Request::Watch(TARGET, 450, 11)
    ]));
    assert!(transport.replies.is_empty());

    // A dead connection must still report failure. Never count a missing
    // reply as Unchanged or give the fallback its own retry budget.
    let short = Request::Watch(TARGET, 450, 10);
    let mut offline = self::session(MockTransport {
        timeouts: [(wait, 0), (short, 0)].into(),
        ..Default::default()
    })?;
    offline.v1 = false;
    offline.retry_reads = true;
    output.clear();
    offline.execute_line("watch custom.7 shape --count 3", &mut output)?;
    assert!(String::from_utf8_lossy(&output).contains("Wait timed out, Watch retry failed"));
    assert!(
        offline
            .client
            .into_transport()
            .requests
            .ends_with(&[wait, short])
    );
    Ok(())
}

#[test]
fn watch_uses_periodic_reads_on_earlier_v2_firmware() -> io::Result<()> {
    let mut session = session(MockTransport {
        short_poll_only: true,
        ..Default::default()
    })?;
    session.v1 = false;
    let mut output = Vec::new();
    session.execute_line("watch custom.7 shape --count 2", &mut output)?;
    let transport = session.client.into_transport();
    assert!(transport.requests.ends_with(&[
        Request::Hello,
        Request::Get(TARGET, 450),
        Request::Watch(TARGET, 450, 10)
    ]));
    Ok(())
}

#[test]
fn terminal_watch_reports_progress_and_repeats_a_lost_poll_from_the_same_frame() -> io::Result<()> {
    let poll = Request::Watch(TARGET, 450, 10);
    let mut session = session(MockTransport {
        timeouts: [(poll, 0)].into(),
        ..Default::default()
    })?;
    session.v1 = false;
    session.retry_reads = true;
    session.interactive = true;
    let mut output = Vec::new();
    session.execute_line(
        "watch custom.7 shape --count 3 --interval-ms 20",
        &mut output,
    )?;
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("Watching for changes  2/3 polls"));
    assert!(text.contains("3 polls complete  frame 12"));
    assert!(!text.contains("frame 11"));
    let transport = session.client.into_transport();
    assert!(
        transport
            .requests
            .ends_with(&[poll, poll, Request::Watch(TARGET, 450, 11)])
    );
    Ok(())
}

#[test]
fn repl_recovers_from_bad_input_and_releases_original_channels() -> io::Result<()> {
    let mut session = session(MockTransport::default())?;
    let input = &b"on 60\nchannel 2\non 64\ncc 74 128\ncc 74 90\noff 64\nquit\n"[..];
    let mut output = Vec::new();
    session.repl_stream(input, &mut output)?;
    session.release_notes()?;
    assert_eq!(
        session.client.into_transport().sent,
        vec![
            vec![0x90, 60, 100],
            vec![0x91, 64, 100],
            vec![0xb1, 74, 90],
            vec![0x81, 64, 64],
            vec![0x80, 60, 64],
        ],
    );
    assert!(
        String::from_utf8(output)
            .map_err(io::Error::other)?
            .contains("128")
    );
    Ok(())
}

#[test]
fn panic_is_scoped_to_the_selected_channel() -> io::Result<()> {
    let mut session = session(MockTransport::default())?;
    let input = &b"on 60\nchannel 2\non 64\npanic\n"[..];
    session.repl_stream(input, &mut Vec::new())?;
    session.release_notes()?;
    assert_eq!(
        session.client.into_transport().sent,
        vec![
            vec![0x90, 60, 100],
            vec![0x91, 64, 100],
            vec![0xb1, 123, 0],
            vec![0x80, 60, 64],
        ],
    );
    Ok(())
}

#[test]
fn a_control_only_session_does_not_stop_other_notes_on_exit() -> io::Result<()> {
    let mut session = session(MockTransport::default())?;
    let input = &b"cc 74 42\nquit\n"[..];
    let mut output = Vec::new();
    session.repl_stream(input, &mut output)?;
    assert!(output.is_empty());
    session.release_notes()?;
    assert_eq!(
        session.client.into_transport().sent,
        vec![vec![0xb0, 74, 42]]
    );
    Ok(())
}

#[test]
fn audition_reports_a_failed_note_off_and_keeps_it_for_shutdown() -> io::Result<()> {
    let mut session = session(MockTransport {
        fail_note_off: true,
        ..MockTransport::default()
    })?;
    let result = session.execute(
        Command::Note {
            number: 60,
            velocity: 100,
            duration_ms: 1,
        },
        &mut Vec::new(),
    );
    assert_eq!(
        result.err().map(|error| error.kind()),
        Some(io::ErrorKind::BrokenPipe)
    );
    session.release_notes()?;
    assert_eq!(
        session.client.into_transport().sent,
        vec![vec![0x90, 60, 100], vec![0x80, 60, 64], vec![0x80, 60, 64]],
    );
    Ok(())
}

#[test]
fn alias_selection_queries_the_live_channel_each_time() -> io::Result<()> {
    let mut session = session(MockTransport {
        graph_channels: VecDeque::from([2, 1]),
        ..MockTransport::default()
    })?;
    let input = &b"select tb303_1\non 60\nselect tb303_1\non 64\nquit\n"[..];
    session.repl_stream(input, &mut Vec::new())?;
    session.release_notes()?;
    let transport = session.client.into_transport();
    assert!(transport.graph_channels.is_empty());
    let musical: Vec<_> = transport
        .sent
        .into_iter()
        .filter(|bytes| !protocol::is_remote(bytes))
        .collect();
    assert_eq!(
        musical,
        vec![
            vec![0x92, 60, 100],
            vec![0x91, 64, 100],
            vec![0x81, 64, 64],
            vec![0x82, 60, 64]
        ],
    );
    Ok(())
}

#[test]
fn discovers_an_unknown_voice_and_previews_linked_cc_without_playing() -> io::Result<()> {
    let mut session = session(MockTransport::default())?;
    session.v1 = false;
    let input = &b"hello\ngraph\ninspect custom.7\ncontrols rack.acid\nexplain custom.7 cc 75 64\nselect custom.7\n"[..];
    let mut output = Vec::new();
    session.repl_stream(input, &mut output)?;
    let text = String::from_utf8(output).map_err(io::Error::other)?;
    assert!(!text.contains("wr:"), "{text}");
    assert!(text.contains("Remote v2"));
    assert!(text.contains("custom.7.audio.left -> output0"));
    assert!(text.contains("Track: 2"));
    assert!(text.contains("round,sharp"));
    let preview = text.split_once("CC75  64").expect("explanation").1;
    assert!(preview.contains("sharp"));
    assert!(preview.contains("64 Hz"));
    assert_eq!(session.channel.number(), 4);
    let transport = session.client.into_transport();
    assert!(transport.sent.iter().all(|frame| v2::is_v2(frame)));
    // Each graph command captures one snapshot. Controls and explain
    // reuse the definition loaded by inspect for this revision.
    assert_eq!(
        transport.requests,
        [
            Request::Hello,
            Request::Graph,
            Request::Graph,
            Request::Describe(TARGET),
            Request::Graph,
            Request::Graph,
            Request::Explain(TARGET, 75, 64),
            Request::Graph,
        ]
    );
    Ok(())
}

#[test]
fn targeted_edits_and_polling_keep_the_captured_binding() -> io::Result<()> {
    let mut session = session(MockTransport::default())?;
    session.v1 = false;
    let mut output = Vec::new();
    let input=&b"set custom.7 shape sharp\nget custom.7 shape\nwatch custom.7 shape --count 3 --interval-ms 20\n"[..];
    session.repl_stream(input, &mut output)?;
    let text = String::from_utf8(output).map_err(io::Error::other)?;
    assert!(!text.contains("wr:"), "{text}");
    assert!(text.contains("Queued custom.7 shape sharp"));
    assert_eq!(text.matches("round  clip  base sharp  frame 10").count(), 2);
    assert!(!text.contains("frame 11"));
    assert!(text.contains("round  program  base round  frame 12"));
    assert!(!text.contains("polls"));
    assert_eq!(session.channel.number(), 1);
    let transport = session.client.into_transport();
    assert!(transport.requests.contains(&Request::Set(TARGET, 450, 1.)));
    assert!(transport.sent.iter().all(|frame| v2::is_v2(frame)));
    Ok(())
}

#[test]
fn invalid_edits_never_fall_back_to_channel_midi() -> io::Result<()> {
    let mut session = session(MockTransport::default())?;
    let mut output = Vec::new();
    session.execute_line("set custom.7 shape sharp", &mut output)?;
    session.v1 = false;
    let input=&b"set rack.acid shape sharp\nset custom_7 shape sharp\nset custom.1 shape sharp\nset custom.7 pitch 64\nset custom.7 shape 0.5\nset custom.7 shape NaN\n"[..];
    session.repl_stream(input, &mut output)?;
    let text = String::from_utf8(output).map_err(io::Error::other)?;
    assert_eq!(text.matches("wr:").count(), 7, "{text}");
    let transport = session.client.into_transport();
    assert!(transport.sent.iter().all(|frame| v2::is_v2(frame)));
    assert!(
        transport
            .requests
            .iter()
            .all(|r| matches!(r, Request::Graph | Request::Describe(_)))
    );
    Ok(())
}
