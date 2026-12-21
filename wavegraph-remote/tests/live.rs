//! Live loop wire format, transaction integrity, and typed client behavior.
#![cfg(feature = "live")]

extern crate alloc;
use alloc::collections::VecDeque;
use core::time::Duration;
use std::io;
use wavegraph_remote::{
    Client, Transport,
    protocol::{MAX_FRAME, MAX_PAYLOAD},
    v2::{
        self, Error, Target,
        live::{
            self, Action, Beat, BeatDuration, Chunk, MidiMessage, Note, Phrase, PhraseEvent, Reply,
            Request, Status, Timed, Upload, When,
        },
    },
};

const TARGET: Target = Target {
    session: u32::MAX,
    revision: 9,
    node: 227,
    generation: 0x8000_0001,
};
const ID: u32 = 0x807f_ffff;

fn begin(count: u16) -> Request {
    Request::Begin {
        target: TARGET,
        when: When::Bar,
        length: BeatDuration::whole(2),
        count,
    }
}

fn chunk(offset: u16, events: &[Timed<PhraseEvent>]) -> Request {
    Request::Chunk {
        upload: ID,
        offset,
        events: Chunk::new(events).expect("fits in one chunk"),
    }
}

fn event(at: u32) -> Timed<PhraseEvent> {
    Timed::new(
        Beat::whole(at),
        PhraseEvent::Set {
            parameter: u16::MAX,
            value: -0.75,
        },
    )
}

#[test]
fn records_round_trip_and_preserve_ordinary_v2() {
    let mut frame = [0; MAX_FRAME];
    let mut scratch = [0; MAX_PAYLOAD];
    for req in [
        begin(4096),
        chunk(4092, &[event(0); 4]),
        Request::Commit { upload: ID },
        Request::Stop(TARGET, When::Now),
        Request::Cancel(TARGET),
        Request::Status(TARGET),
    ] {
        let n = live::encode_request(ID, req, &mut frame).expect("request");
        assert!(v2::is_live_request(&frame[..n]));
        assert_eq!(
            live::decode_request(&frame[..n], &mut scratch),
            Ok((ID, req))
        );
        assert!(v2::decode_request(&frame[..n], &mut scratch).is_err());
    }
    let n = v2::encode_request(ID, v2::Request::Describe(TARGET), &mut frame).expect("describe");
    assert!(!v2::is_live_request(&frame[..n]));
    assert!(live::decode_request(&frame[..n], &mut scratch).is_err());

    for reply in [
        Reply::Queued,
        Reply::Error(Error::Stale),
        Reply::Launched(u64::MAX),
        Reply::Status(Status::default()),
        Reply::Status(Status {
            active: Some(1),
            pending: Some((When::Beat, None)),
        }),
        Reply::Status(Status {
            active: Some(u64::MAX),
            pending: Some((When::Bar, Some(8))),
        }),
    ] {
        let n = live::encode_reply(ID, reply, &mut frame).expect("reply");
        assert_eq!(
            live::decode_reply(&frame[..n], &mut scratch),
            Ok((ID, reply))
        );
        assert!(!v2::is_live_request(&frame[..n]));
    }
}

#[test]
fn malformed_data_cannot_be_accepted_as_a_partial_phrase() {
    let mut frame = [0; MAX_FRAME];
    assert!(live::encode_request(ID, begin(4097), &mut frame).is_err());
    assert!(live::encode_reply(ID, Reply::Launched(0), &mut frame).is_err());
    assert!(Chunk::new(&[]).is_err());
    assert!(Chunk::new(&[event(0); 5]).is_err());
    for invalid in [
        PhraseEvent::Midi(MidiMessage::Control(120, 0)),
        PhraseEvent::Slide(Note {
            number: 32,
            velocity: 0,
        }),
        PhraseEvent::Set {
            parameter: 12,
            value: f32::NAN,
        },
    ] {
        let request = chunk(0, &[Timed::new(Beat::ZERO, invalid)]);
        assert!(live::encode_request(ID, request, &mut frame).is_err());
    }
    let n = live::encode_request(ID, chunk(0, &[event(0)]), &mut frame).expect("single edit");
    frame[n - 2] = 0xf7;
    assert!(live::decode_request(&frame[..n - 1], &mut [0; MAX_PAYLOAD]).is_err());
}

#[test]
fn failed_transfers_do_not_leave_a_committable_prefix() {
    let mut upload = Upload::default();
    let commit = Request::Commit { upload: ID };
    for bad in [
        commit,
        Request::Commit { upload: 0 },
        chunk(0, &[event(1)]),
        chunk(2, &[event(1)]),
        chunk(1, &[event(0)]),
        chunk(1, &[event(3)]),
        chunk(1, &[event(1), event(1)]),
    ] {
        upload.accept(ID, begin(2)).expect("begin");
        upload
            .accept(1, chunk(0, &[event(1)]))
            .expect("first event");
        assert!(matches!(upload.accept(2, bad), Err(Error::Invalid)));
        assert_eq!(upload.target(), None);
        assert!(upload.accept(3, commit).is_err());
    }
    for interrupt in [Request::Stop(TARGET, When::Now), Request::Cancel(TARGET)] {
        upload.accept(ID, begin(0)).expect("rest");
        upload.accept(1, interrupt).expect("interrupt");
        assert!(upload.accept(2, commit).is_err());
    }
    upload.accept(ID, begin(1)).expect("uncommitted");
    upload.accept(3, begin(0)).expect("new rest");
    assert!(
        matches!(upload.accept(4, Request::Commit {upload: 3}), Ok(Action::Launch { events, .. }) if events.is_empty())
    );
    assert!(upload.accept(5, Request::Commit { upload: 3 }).is_err());
}

#[derive(Default)]
struct Peer {
    requests: Vec<Request>,
    responses: VecDeque<Vec<u8>>,
    reject_chunk: bool,
}

impl Transport for Peer {
    fn send(&mut self, message: &[u8]) -> io::Result<()> {
        let (id, request) =
            live::decode_request(message, &mut [0; MAX_PAYLOAD]).map_err(io::Error::other)?;
        self.requests.push(request);
        let reply = match request {
            Request::Commit { .. } => Reply::Launched(27),
            Request::Chunk { .. } if self.reject_chunk => Reply::Error(Error::Busy),
            _ => Reply::Queued,
        };
        // An earlier exchange's error must not interrupt this upload.
        for (request, response) in [
            (id.wrapping_sub(1), Reply::Error(Error::Stale)),
            (id, reply),
        ] {
            let mut frame = [0; MAX_FRAME];
            let n = live::encode_reply(request, response, &mut frame).map_err(io::Error::other)?;
            self.responses.push_back(frame[..n].to_vec());
        }
        Ok(())
    }

    fn receive(&mut self, _timeout: Duration) -> io::Result<Vec<u8>> {
        self.responses
            .pop_front()
            .ok_or_else(|| io::ErrorKind::TimedOut.into())
    }
}

#[test]
fn client_keeps_same_beat_order_across_chunks_and_stops_on_rejection()
-> Result<(), Box<dyn core::error::Error>> {
    let timeout = Duration::from_secs(2);
    let third = BeatDuration::new(1, 3).ok_or("triplet")?;
    let at = Beat::from(third);
    let phrase = Phrase::new(BeatDuration::whole(2))
        .accent(Beat::ZERO, 36, third)?
        .control(at, 74, 32)?
        .control(at, 102, 127)?
        .slide(
            at,
            Note {
                number: 43,
                velocity: 97,
            },
            third,
        )?
        .control(at, 102, 0)?;
    let mut client = Client::new(Peer::default());
    assert_eq!(client.launch_loop(TARGET, &phrase, When::Bar, timeout)?, 27);
    let records = client.into_transport().requests;
    let [
        first,
        Request::Chunk {
            upload,
            offset: 0,
            events: a,
        },
        Request::Chunk {
            upload: next,
            offset: 4,
            events: b,
        },
        commit,
    ] = records.as_slice()
    else {
        return Err("expected begin, two chunks, and commit".into());
    };
    assert_eq!(*first, begin(7));
    assert_eq!(upload, next);
    assert_eq!(*commit, Request::Commit { upload: *upload });
    assert_eq!([a.as_slice(), b.as_slice()].concat(), phrase.compile()?);

    let mut client = Client::new(Peer {
        reject_chunk: true,
        ..Peer::default()
    });
    let error = client
        .launch_loop(TARGET, &phrase, When::Bar, timeout)
        .expect_err("busy");
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(client.into_transport().requests.len(), 2);
    Ok(())
}
