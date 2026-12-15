//! Wire tests also run when the library is built without `std`.

use wavegraph_remote::protocol::{
    self, ErrorCode, MAX_FRAME, MAX_PAYLOAD, Message, NodeRef, ProtocolError, SnapshotMeta,
};

fn encoded(request: u32, message: Message<'_>) -> Vec<u8> {
    let mut frame = [0; MAX_FRAME];
    let len = protocol::encode(request, message, &mut frame).expect("valid record");
    frame[..len].to_vec()
}

#[test]
fn records_round_trip_all_field_widths_without_midi_status_bytes() {
    let program: Vec<u8> = (128..206).collect();
    let messages = [
        Message::Query,
        Message::Begin {
            meta: SnapshotMeta {
                session: u32::MAX,
                revision: 0x80_ff_7f_00,
                first_frame: u64::MAX,
                nodes: 255,
                code_len: 4096,
            },
            outputs: &[0, 127, 128, 255],
        },
        Message::Node(NodeRef {
            id: 255,
            generation: u32::MAX,
            alias: "tb303_1",
            kind: "wavegraph-303",
            midi_channel: Some(15),
            inlets: &[1, 0],
            outlets: &[0, 1],
        }),
        Message::Code {
            offset: u16::MAX,
            bytes: &program,
        },
        Message::End,
        Message::Error(ErrorCode::Busy),
        Message::Error(ErrorCode::NotReady),
        Message::Error(ErrorCode::Unsupported),
    ];
    for request in [0, 127, 128, u32::MAX] {
        for message in messages {
            let frame = encoded(request, message);
            assert_eq!(frame.first(), Some(&0xf0));
            assert_eq!(frame.last(), Some(&0xf7));
            assert!(
                frame[1..]
                    .split_last()
                    .expect("terminator")
                    .1
                    .iter()
                    .all(|b| *b < 128)
            );
            let mut scratch = [0; MAX_PAYLOAD];
            assert_eq!(
                protocol::decode(&frame, &mut scratch),
                Ok((request, message))
            );
        }
    }
}

#[test]
fn malformed_headers_and_truncated_records_are_rejected() {
    let frame = encoded(
        42,
        Message::Node(NodeRef {
            id: 0,
            generation: 7,
            alias: "wavetable",
            kind: "wavegraph-wavetable",
            midi_channel: Some(1),
            inlets: &[1],
            outlets: &[0],
        }),
    );
    let mut scratch = [0; MAX_PAYLOAD];
    for length in 0..frame.len() {
        assert!(protocol::decode(&frame[..length], &mut scratch).is_err());
    }
    for (index, value) in [(0, 0), (1, 0), (4, 2), (5, 127), (6, 128), (10, 16)] {
        let mut bad = frame.clone();
        bad[index] = value;
        assert!(protocol::decode(&bad, &mut scratch).is_err());
    }
    let mut trailing = frame;
    trailing.push(0);
    assert!(protocol::decode(&trailing, &mut scratch).is_err());
}

#[test]
fn packing_requires_canonical_masks_and_consumes_the_whole_payload() {
    let mut scratch = [0; MAX_PAYLOAD];
    let mut bad = encoded(4, Message::Error(ErrorCode::Busy));
    // Only one data byte follows the final mask, so bit 1 is unused.
    bad[11] = 2;
    assert!(protocol::decode(&bad, &mut scratch).is_err());
    let mut bad = encoded(4, Message::Query);
    bad.insert(11, 0); // A mask without data is invalid.
    assert!(protocol::decode(&bad, &mut scratch).is_err());
    bad.insert(12, 0); // Query has no payload, even if packing is valid.
    assert!(protocol::decode(&bad, &mut scratch).is_err());
}

#[test]
fn capacity_and_field_limits_are_checked_before_use() {
    let mut frame = [0; MAX_FRAME];
    assert_eq!(
        protocol::encode(1, Message::Query, &mut []),
        Err(ProtocolError::Capacity)
    );
    assert_eq!(
        protocol::encode(
            1,
            Message::Code {
                offset: 0,
                bytes: &[0; MAX_PAYLOAD]
            },
            &mut frame
        ),
        Err(ProtocolError::Capacity)
    );
    let mut node = NodeRef {
        id: 0,
        generation: 0,
        alias: "tb303",
        kind: "wavegraph-303",
        midi_channel: None,
        inlets: &[1],
        outlets: &[0],
    };
    for alias in ["", "303", "_tb303", "two words", "tb/303", "tb303:1", "é"] {
        node.alias = alias;
        assert_eq!(
            protocol::encode(1, Message::Node(node), &mut frame),
            Err(ProtocolError::Value)
        );
    }
    node.alias = "tb303";
    node.midi_channel = Some(16);
    assert_eq!(
        protocol::encode(1, Message::Node(node), &mut frame),
        Err(ProtocolError::Value)
    );
    node.midi_channel = None;
    node.inlets = &[2];
    assert_eq!(
        protocol::encode(1, Message::Node(node), &mut frame),
        Err(ProtocolError::Value)
    );
    let bytes = encoded(
        1,
        Message::Code {
            offset: 0,
            bytes: &[255],
        },
    );
    assert_eq!(
        protocol::decode(&bytes, &mut [0; 1]),
        Err(ProtocolError::Capacity)
    );
}

#[test]
fn snapshot_name_mode_is_an_opt_in_with_a_legacy_rejection() {
    use protocol::GraphRequest::{Aliases, Instances, Unsupported};
    let id = u32::MAX;
    let query = encoded(id, Message::Query);
    let instances = protocol::query_instances(id);
    assert_eq!(protocol::snapshot_request(&query), Some((id, Aliases)));
    assert_eq!(
        protocol::snapshot_request(&instances),
        Some((id, Instances))
    );
    // The older firmware classifies this exact envelope as an unsupported request.
    assert_eq!(protocol::graph_request(&instances), Some((id, false)));
    // The older desktop RPC attempts to decode it as a response; an empty
    // Begin has no header and is rejected in the same way.
    assert!(protocol::decode(&instances, &mut [0; MAX_PAYLOAD]).is_err());
    assert_eq!(
        protocol::snapshot_request(&encoded(id, Message::End)),
        Some((id, Unsupported))
    );
    assert_eq!(
        protocol::snapshot_request(&instances[..instances.len().saturating_sub(1)]),
        None
    );
    let mut wrong_version = instances;
    wrong_version[4] = 2;
    assert_eq!(protocol::snapshot_request(&wrong_version), None);
}

#[test]
fn correlation_can_be_read_before_a_foreign_versions_payload() {
    let mut frame = encoded(0xdead_beef, Message::Query);
    frame[4] = 2;
    assert_eq!(protocol::request_id(&frame), Ok(0xdead_beef));
    assert_eq!(
        protocol::decode(&frame, &mut [0; MAX_PAYLOAD]),
        Err(ProtocolError::Version)
    );
}

#[test]
fn shutdown_requires_a_complete_v1_record_without_a_payload() {
    let frame = protocol::shutdown(u32::MAX);
    assert_eq!(
        frame,
        [0xf0, 0x7d, b'W', b'G', 1, 7, 127, 127, 127, 127, 15, 0xf7]
    );
    assert!(protocol::is_shutdown(&frame));
    for (index, value) in [(0, 0), (4, 2), (5, 1), (6, 128), (10, 16), (11, 0)] {
        let mut bad = frame;
        bad[index] = value;
        assert!(!protocol::is_shutdown(&bad));
    }
    assert!(!protocol::is_shutdown(&frame[..11]));
    let mut extra = frame.to_vec();
    extra.insert(11, 0);
    assert!(!protocol::is_shutdown(&extra));
}

#[test]
fn catalog_records_fit_one_midi_message_and_preserve_every_artwork_byte() {
    use wavegraph_remote::media::{self, Failure, Field, Record, TrackId};
    let id = TrackId {
        catalog: 0xfeed_0123_4567_89ab,
        index: u32::MAX,
    };
    assert_eq!(id.to_string().parse::<TrackId>(), Ok(id));
    let image: Vec<u8> = (0..=u8::MAX).collect();
    let mut received = Vec::new();
    let mut frame = [0; MAX_FRAME];
    let mut scratch = [0; MAX_PAYLOAD];
    loop {
        let offset = u32::try_from(received.len()).expect("fixture size");
        let record = media::field_chunk(id, Field::CoverArt, offset, &image).expect("valid offset");
        let n = media::encode(19, record, &mut frame).expect("one SysEx frame");
        let message = &frame[..n];
        assert!(media::is_media(message));
        assert!(message[1..n.saturating_sub(1)].iter().all(|b| *b < 128));
        let (request, reply) = media::decode(message, &mut scratch).expect("valid packing");
        assert_eq!((request, reply), (19, record));
        let Record::Data { more, bytes, .. } = reply else {
            unreachable!()
        };
        received.extend_from_slice(bytes);
        if !more {
            break;
        }
    }
    assert_eq!(received, image);
    assert_eq!(
        media::field_chunk(id, Field::Title, 1, b""),
        Err(Failure::Invalid)
    );
    assert_eq!(
        media::field_chunk(id, Field::TitleFromFilename, 0, &[0, 1]),
        Err(Failure::TooLarge)
    );
    assert!(
        media::encode(
            1,
            Record::Play {
                track: TrackId::FIRST,
                node: 1
            },
            &mut frame
        )
        .is_err()
    );
    assert!(
        media::encode(
            1,
            Record::Read {
                track: TrackId::FIRST,
                field: Field::Filename,
                offset: 1
            },
            &mut frame
        )
        .is_err()
    );
}

#[cfg(feature = "library")]
#[test]
fn a_usb_endpoint_can_resolve_a_card_selection_without_allocating() -> Result<(), &'static str> {
    use core::{convert::Infallible, num::NonZeroU64};
    use wavegraph_media::{Library, Storage};
    use wavegraph_remote::media::{self, Failure, Field, Record, Selection, TrackId};
    struct Card;
    impl Storage for Card {
        type Entry<'a> = u8;
        type Metadata<'a> = &'a str;
        type Source = u32;
        type Error = Infallible;
        fn entry(&self, index: u32) -> Result<Option<u8>, Infallible> {
            Ok((index == 0).then_some(0))
        }
        fn metadata(&self, index: u32) -> Result<Option<&str>, Infallible> {
            Ok((index == 0).then_some("Open Decks"))
        }
        fn source(&self, index: u32) -> Result<Option<u32>, Infallible> {
            Ok((index == 0).then_some(720))
        }
    }
    let library = Library::mount(Card, NonZeroU64::new(7).expect("nonzero mount"));
    let mut frame = [0u8; MAX_FRAME];
    let mut scratch = [0u8; MAX_PAYLOAD];
    let request = Record::Read {
        track: TrackId::FIRST,
        field: Field::Title,
        offset: 0,
    };
    let n = media::encode(3, request, &mut frame).map_err(|_| "request frame")?;
    let (id, request) = media::decode(&frame[..n], &mut scratch).map_err(|_| "USB MIDI payload")?;
    let Selection::Read {
        track,
        field,
        offset,
        metadata,
    } = media::resolve(&library, request).map_err(|_| "first track")?
    else {
        return Err("expected metadata");
    };
    let chunk =
        media::field_chunk(track, field, offset, metadata.as_bytes()).map_err(|_| "title fits")?;
    assert!(media::encode(id, chunk, &mut frame).is_ok());
    assert!(matches!(
        media::resolve(&library, Record::Play { track, node: 1 }),
        Ok(Selection::Play {
            source: 720,
            node: 1
        })
    ));
    let stale = TrackId {
        catalog: 6,
        ..track
    };
    assert!(matches!(
        media::resolve(
            &library,
            Record::Play {
                track: stale,
                node: 1
            }
        ),
        Err(Failure::Stale)
    ));
    Ok(())
}
