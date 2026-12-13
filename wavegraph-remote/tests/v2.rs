//! Wire compatibility and validation without enabling the host client.

use wavegraph_core::parameter::{ParameterOwner, State};
use wavegraph_remote::{
    bank, discovery, media,
    protocol::{self, MAX_FRAME, MAX_PAYLOAD, ProtocolError},
    v2::{self, Error, READ, Reply, Request, Target, WATCH, WRITE},
};

const TARGET: Target = Target {
    session: u32::MAX,
    revision: 0x007f_80ff,
    node: 255,
    generation: 0x8000_0001,
};

const ID: u32 = 0x80ff_007f;
const CURSOR: v2::Watch = v2::Watch {
    state: State {
        base: 0.25,
        effective: 0.75,
        owner: ParameterOwner::Clip,
    },
    wait_ms: 500,
};

fn check_envelope(frame: &[u8]) {
    assert!(v2::is_v2(frame));
    assert!(!bank::is_bank(frame));
    assert!(!media::is_media(frame));
    assert_eq!(protocol::request_id(frame), Ok(ID));
    assert_eq!(protocol::snapshot_request(frame), None);
    assert!(!protocol::is_shutdown(frame));
    assert_eq!(frame.first(), Some(&0xf0));
    let (&end, body) = frame[1..].split_last().expect("framed");
    assert_eq!(end, 0xf7);
    assert!(body.iter().all(|&byte| byte < 0x80));
}

#[test]
fn requests_keep_the_full_target_and_set_in_native_units() {
    let mut frame = [0; MAX_FRAME];
    let mut scratch = [0; MAX_PAYLOAD];
    for request in [
        Request::Hello,
        Request::Graph,
        Request::Describe(TARGET),
        Request::Get(TARGET, 0),
        Request::Set(TARGET, u16::MAX, 315.125),
        Request::Set(TARGET, 1, -0.5),
        Request::Watch(TARGET, 74, u64::MAX),
        Request::Wait(TARGET, u16::MAX, CURSOR),
        Request::Explain(TARGET, 75, 127),
    ] {
        let len = v2::encode_request(ID, request, &mut frame).expect("request");
        // All discovery requests must fit in one 64-byte FM-1 USB packet.
        assert!(len.div_ceil(3) <= 16, "{request:?} exceeds one transfer");
        if matches!(request, Request::Wait(..)) {
            assert_eq!(len, 42);
        }
        let bytes = &frame[..len];
        check_envelope(bytes);
        assert_eq!(v2::decode_request(bytes, &mut scratch), Ok((ID, request)));
        assert!(v2::decode_reply(bytes, &mut scratch).is_err());
        for i in 0..len {
            assert!(v2::decode_request(&bytes[..i], &mut scratch).is_err());
        }
    }
}

fn round_trip(reply: Reply<'_>) {
    let mut frame = [0; MAX_FRAME];
    let mut scratch = [0; MAX_PAYLOAD];
    let len = v2::encode_reply(ID, reply, &mut frame).expect("reply");
    let bytes = &frame[..len];
    check_envelope(bytes);
    assert_eq!(v2::decode_reply(bytes, &mut scratch), Ok((ID, reply)));
    assert!(v2::decode_request(bytes, &mut scratch).is_err());
}

#[test]
fn graph_supports_all_object_indices_and_separates_scopes_from_ports() {
    for msg in [
        Reply::Hello {
            operations: READ | WATCH | v2::WAIT,
        },
        Reply::Hello {
            operations: READ | WRITE | WATCH,
        },
        Reply::Begin {
            session: u32::MAX,
            revision: u32::MAX,
            first_frame: u64::MAX,
            nodes: 256,
            code_len: u16::MAX,
            outputs: &[0, 127, 128, 255],
        },
        Reply::Node {
            id: 255,
            generation: u32::MAX,
            channel: Some(15),
            serial: Some(u32::MAX),
            track: Some(u32::MAX),
            definition: Some(0),
            inputs: 1,
            outputs: 2,
            kind: "tr909",
        },
        Reply::Alias("rack.drums_1"),
        Reply::Port {
            signal: false,
            name: None,
        },
        Reply::Port {
            signal: true,
            name: Some("audio.left"),
        },
        Reply::Port {
            signal: true,
            name: Some("kick"),
        },
        Reply::Node {
            id: 0,
            generation: 0,
            channel: None,
            serial: None,
            track: None,
            definition: None,
            inputs: 0,
            outputs: 0,
            kind: "wavegraph-fx",
        },
        Reply::Code(0, &[255; MAX_PAYLOAD - 2]),
        Reply::End,
    ] {
        round_trip(msg);
    }
}

#[test]
fn descriptions_and_observations_preserve_native_units_and_ownership() {
    for reply in [
        Reply::Count(0),
        Reply::Count(u16::MAX),
        Reply::Parameter {
            id: 18,
            key: "muffler",
            label: "Muffler",
            unit: "",
            min: 0.,
            max: 2.,
            integer: true,
            operations: READ | WRITE,
            ccs: &[18],
            choices: 3,
        },
        Reply::Choice("off"),
        Reply::Parameter {
            id: 17,
            key: "kick_decay",
            label: "Kick decay",
            unit: "%",
            min: 0.,
            max: 100.,
            integer: true,
            operations: READ | WATCH,
            ccs: &[17, 75],
            choices: 0,
        },
        Reply::Parameter {
            id: u16::MAX,
            key: "frequency",
            label: "Fréquence",
            unit: "Hz",
            min: 62.,
            max: 8000.,
            integer: false,
            operations: READ,
            ccs: &[],
            choices: 0,
        },
        Reply::Mapped(17, 50.),
        Reply::Queued,
        Reply::Unchanged,
    ] {
        round_trip(reply);
    }
    for owner in [
        ParameterOwner::Manual,
        ParameterOwner::Program,
        ParameterOwner::Clip,
    ] {
        round_trip(Reply::Value {
            frame: u64::MAX,
            state: State {
                base: 315.125,
                effective: 707.,
                owner,
            },
        });
    }
    for error in [
        Error::Busy,
        Error::NotReady,
        Error::Unsupported,
        Error::Stale,
        Error::Invalid,
    ] {
        round_trip(Reply::Error(error));
    }
}

#[test]
fn v2_envelope_and_operation_codes_are_unambiguous() {
    let mut scratch = [0; MAX_PAYLOAD];
    let mut hello = [0xf0, 0x7d, b'W', b'G', 2, 32, 1, 0, 0, 0, 0, 0xf7];
    assert_eq!(
        v2::decode_request(&hello, &mut scratch),
        Ok((1, Request::Hello))
    );
    assert_eq!(
        protocol::decode(&hello, &mut scratch),
        Err(ProtocolError::Version)
    );
    hello[4] = 1;
    assert!(!v2::is_v2(&hello));
    assert_eq!(
        v2::decode_request(&hello, &mut scratch),
        Err(ProtocolError::Version)
    );
    let mut port = [0xf0, 0x7d, b'W', b'G', 2, 68, 1, 0, 0, 0, 0, 0, 1, 0xf7];
    assert_eq!(
        v2::decode_reply(&port, &mut scratch),
        Ok((
            1,
            Reply::Port {
                signal: true,
                name: None
            }
        ))
    );
    port[12] = 2;
    assert_eq!(
        v2::decode_reply(&port, &mut scratch),
        Err(ProtocolError::Value)
    );
    port[12] = 1;
    port[11] = 2;
    assert_eq!(
        v2::decode_reply(&port, &mut scratch),
        Err(ProtocolError::Frame)
    );
    port[11] = 0;
    port[5] = 32;
    assert_eq!(
        v2::decode_request(&port, &mut scratch),
        Err(ProtocolError::Frame)
    );
}

#[test]
fn native_edit_wire_fixture() {
    let mut frame = [
        0xf0, 0x7d, b'W', b'G', 2, 36, 42, 0, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 0, 3, 4, 0, 0, 0,
        74, 12, 0, 0, 16, 29, 67, 0xf7,
    ];
    let target = Target {
        session: 1,
        revision: 2,
        node: 3,
        generation: 4,
    };
    let request = Request::Set(target, 74, 315.125);
    let mut scratch = [0; MAX_PAYLOAD];
    assert_eq!(v2::decode_request(&frame, &mut scratch), Ok((42, request)));
    let mut out = [0; MAX_FRAME];
    let len = v2::encode_request(42, request, &mut out).expect("valid edit");
    assert_eq!(out[..len], frame);

    // A peer supplies a NaN in a correctly packed frame.
    frame[27..33].copy_from_slice(&[8, 0, 0, 0, 64, 127]);
    assert_eq!(
        v2::decode_request(&frame, &mut scratch),
        Err(ProtocolError::Value)
    );
}

#[test]
fn invalid_fields_are_rejected_before_submission() {
    let mut frame = [0; MAX_FRAME];
    for request in [
        Request::Set(TARGET, 0, f32::NAN),
        Request::Set(TARGET, 0, f32::INFINITY),
        Request::Explain(TARGET, 128, 0),
        Request::Explain(TARGET, 0, 128),
        Request::Wait(
            TARGET,
            0,
            v2::Watch {
                wait_ms: 0,
                ..CURSOR
            },
        ),
        Request::Wait(
            TARGET,
            0,
            v2::Watch {
                wait_ms: 501,
                ..CURSOR
            },
        ),
        Request::Wait(
            TARGET,
            0,
            v2::Watch {
                state: State::program(f32::NAN),
                ..CURSOR
            },
        ),
    ] {
        assert_eq!(
            v2::encode_request(ID, request, &mut frame),
            Err(ProtocolError::Value)
        );
    }
    for reply in [
        Reply::Alias("tb303.1"),
        Reply::Alias("rack..voice"),
        Reply::Port {
            signal: true,
            name: Some("1.out"),
        },
        Reply::Port {
            signal: true,
            name: Some(""),
        },
        Reply::Hello {
            operations: v2::WAIT,
        },
        Reply::Hello { operations: 16 },
        Reply::Choice("hi\n"),
        Reply::Mapped(0, f32::NEG_INFINITY),
        Reply::Parameter {
            id: 0,
            key: "p",
            label: "P",
            unit: "",
            min: 0.,
            max: 1.,
            integer: true,
            operations: READ,
            ccs: &[10, 10],
            choices: 2,
        },
        Reply::Code(0, &[]),
    ] {
        assert_eq!(
            v2::encode_reply(ID, reply, &mut frame),
            Err(ProtocolError::Value)
        );
    }
    assert_eq!(
        v2::encode_reply(ID, Reply::Code(0, &[0; MAX_PAYLOAD - 1]), &mut frame),
        Err(ProtocolError::Capacity)
    );
    assert_eq!(
        v2::encode_request(ID, Request::Hello, &mut []),
        Err(ProtocolError::Capacity)
    );
}

#[test]
fn long_polls_follow_the_state_of_the_binding_across_audio_blocks() {
    let query = Request::Wait(TARGET, 74, CURSOR);
    let state = CURSOR.state;
    for frame in [128, 256, 44100] {
        assert_eq!(discovery::observe(query, frame, state, false), None);
        assert_eq!(
            discovery::observe(query, frame, state, true),
            Some(Reply::Unchanged)
        );
    }
    for changed in [
        State { base: 0.5, ..state },
        State {
            effective: 0.5,
            ..state
        },
        State {
            owner: ParameterOwner::Manual,
            ..state
        },
    ] {
        for expired in [false, true] {
            assert_eq!(
                discovery::observe(query, 256, changed, expired),
                Some(Reply::Value {
                    frame: 256,
                    state: changed
                })
            );
        }
    }
}
