use super::super::{BLOCK, LIMIT, decoder, read_frame};
use super::{FIXTURE, Format, Header, Outcome, Workspace};
use fm1_fat32::Volume;
use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

#[test]
fn adts_layout_and_rate() {
    let mut h = [0xff, 0xf1, 0x50, 0x80, 1, 0xff, 0xfc];
    assert_eq!(
        Header::parse(&h),
        Ok(Header {
            rate: 44_100,
            skip: 7,
            bytes: 15,
        })
    );
    h[1] = 0xf8;
    h[2] = 0x4c;
    assert_eq!(
        Header::parse(&h),
        Ok(Header {
            rate: 48_000,
            skip: 9,
            bytes: 15,
        })
    );
    h[6] |= 1;
    assert_eq!(Header::parse(&h), Err(Format::Aac));
    h[6] &= !1;
    h[2] = 0x58;
    assert_eq!(Header::parse(&h), Err(Format::Rate(24_000)));
    h[2] = 0x40;
    assert_eq!(Header::parse(&h), Err(Format::Rate(96_000)));
    h[2] = 0x7c;
    assert_eq!(Header::parse(&h), Err(Format::Rate(0)));
    h[2] = 0x50;
    h[3] = 0x40;
    assert_eq!(Header::parse(&h), Err(Format::Channels));
    h[3] = 0x80;
    h[4] = 0;
    assert_eq!(Header::parse(&h), Err(Format::Aac));
}

fn atom(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let size = u32::try_from(data.len() + 8).expect("fixture");
    let mut bytes = size.to_be_bytes().to_vec();
    bytes.extend(name);
    bytes.extend(data);
    bytes
}

fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut data = vec![
        tag,
        0x80,
        0x80,
        0x80,
        u8::try_from(body.len()).expect("short"),
    ];
    data.extend(body);
    data
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|n| n.to_be_bytes()).collect()
}

// Package the codec's generated stereo fixture as two chunks with a gap.
// Locate moov after mdat so the first decode must seek backwards.
pub(super) fn movie(repeats: usize) -> Vec<u8> {
    let mut file = atom(b"ftyp", b"M4A \0\0\0\0isom");
    let first = u32::try_from(file.len() + 8).expect("offset");
    let units = u32::try_from(6 * repeats).expect("short fixture");
    let source = FIXTURE.repeat(repeats);
    let mut stream = source.as_slice();
    let mut sizes = words(&[0, 0, units]);
    let mut offsets = words(&[0, 2, first]);
    let mut audio = Vec::new();
    for i in 0..units {
        if i == 2 {
            audio.extend([0xa5; 83]);
            let next = first + u32::try_from(audio.len()).expect("offset");
            offsets.extend(next.to_be_bytes());
        }
        let header = Header::parse(stream.first_chunk().expect("header")).expect("frame");
        let (data, rest) = stream.split_at(header.bytes);
        let unit = &data[header.skip..];
        sizes.extend(
            u32::try_from(unit.len())
                .expect("access unit")
                .to_be_bytes(),
        );
        audio.extend(unit);
        stream = rest;
    }
    assert!(stream.is_empty());
    file.extend(atom(b"mdat", &audio));

    let mut config = vec![0x40, 0x15];
    config.extend([0; 11]);
    config.extend(descriptor(5, &[0x12, 0x10]));
    let mut es = vec![0, 1, 0];
    es.extend(descriptor(4, &config));
    let mut desc = vec![0; 4];
    desc.extend(descriptor(3, &es));
    let mut entry = vec![0; 28];
    entry.extend(atom(b"esds", &desc));
    let mut descriptions = words(&[0, 1]);
    descriptions.extend(atom(b"mp4a", &entry));
    let mut tables = atom(b"stsd", &descriptions);
    tables.extend(atom(b"stco", &offsets));
    tables.extend(atom(b"stsc", &words(&[0, 2, 1, 2, 1, 2, units - 2, 1])));
    tables.extend(atom(b"stsz", &sizes));
    for name in [b"stbl", b"minf", b"mdia", b"trak", b"moov"] {
        tables = atom(name, &tables);
    }
    file.extend(tables);
    file
}

fn decode(data: &[u8], units: usize) -> Vec<[i32; 2]> {
    let bookmark = (units - 3) * 1024;
    let files = [FileSpec {
        short: "TEST    BIN",
        name: "",
        long: false,
        data,
    }];
    embassy_futures::block_on(async {
        let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
            .await
            .expect("mount");
        let start = volume.open_file("TEST.BIN").await.expect("open");
        let mut codec = decoder();
        let mut packet = [0; LIMIT + 2];
        let mut pcm = [[0; BLOCK]; 2];
        let mut first = Vec::new();
        let mut mark = start;
        for pass in 0..2 {
            let mut file = start;
            let mut frames = Vec::new();
            for _ in 0..=units {
                let outcome = read_frame(
                    &mut volume,
                    &mut file,
                    &mut packet,
                    &mut codec,
                    &mut None,
                    &mut None,
                    &mut pcm,
                    false,
                )
                .await
                .expect("read");
                if matches!(outcome, Outcome::End) {
                    break;
                }
                assert!(matches!(outcome, Outcome::Frame(1024)));
                frames.extend((0..1024).map(|i| [pcm[0][i], pcm[1][i]]));
                if frames.len() == bookmark {
                    mark = file;
                }
            }
            assert_eq!(frames.len(), units * 1024);
            let Workspace::Aac(stream) = &mut codec else {
                unreachable!("expected AAC");
            };
            if pass == 0 {
                first = frames;
                stream.restart(0);
            } else {
                assert_eq!(first, frames);
            }
        }
        // Restore a byte cursor inside the second chunk. Two units of
        // preroll precede the final unit. The last read must reach EOF,
        // even when the file still contains a trailing movie header.
        let Workspace::Aac(stream) = &mut codec else {
            unreachable!("expected AAC");
        };
        stream.restart(u32::try_from(bookmark).expect("short fixture"));
        assert_eq!(stream.remaining(), stream.is_mp4().then_some(3072));
        for i in 0..4 {
            let outcome = read_frame(
                &mut volume,
                &mut mark,
                &mut packet,
                &mut codec,
                &mut None,
                &mut None,
                &mut pcm,
                false,
            )
            .await
            .expect("bookmark");
            if i == 3 {
                assert!(matches!(outcome, Outcome::End));
            } else {
                assert!(matches!(outcome, Outcome::Frame(1024)));
            }
        }
        first
    })
}

#[test]
fn packet_boundaries_and_rewind_preserve_stereo() {
    let adts = decode(FIXTURE, 6);
    assert!(adts.iter().any(|pair| pair[0] != pair[1]));
    assert_eq!(decode(&movie(1), 6), adts);
    let mut tagged = b"ID3\x04\0\0\0\0\0\x01X".to_vec();
    tagged.extend(FIXTURE);
    assert_eq!(decode(&tagged, 6), adts);
}

#[test]
fn rewind_and_bookmark_cross_a_size_page_boundary() {
    // 66 units leave two entries on the short second page. The bookmark
    // at unit 63 must reload the first page to finish the last three.
    let adts = FIXTURE.repeat(11);
    assert_eq!(decode(&movie(11), 66), decode(&adts, 66));
}

#[test]
fn two_decks_share_only_packet_and_synthesis_storage() {
    let expected = decode(FIXTURE, 6);
    let m4a = movie(1);
    let files =
        [("A       M4A", m4a.as_slice()), ("B       AAC", FIXTURE)].map(|(short, data)| FileSpec {
            short,
            name: "",
            long: false,
            data,
        });
    embassy_futures::block_on(async {
        let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
            .await
            .expect("mount");
        let mut cursors = [
            volume.open_file("A.M4A").await.expect("A"),
            volume.open_file("B.AAC").await.expect("B"),
        ];
        let mut codecs = [decoder(), decoder()];
        let mut packet = [0; LIMIT + 2];
        let mut pcm = [[0; BLOCK]; 2];
        let mut consumed = [0; 2];
        // Offset the two playheads. The two sample-table chunks and
        // their gap must make no difference to either channel's PCM.
        for side in [0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 1] {
            let outcome = read_frame(
                &mut volume,
                &mut cursors[side],
                &mut packet,
                &mut codecs[side],
                &mut None,
                &mut None,
                &mut pcm,
                false,
            )
            .await
            .expect("read");
            assert!(matches!(outcome, Outcome::Frame(1024)));
            for i in 0..1024 {
                assert_eq!([pcm[0][i], pcm[1][i]], expected[consumed[side] + i]);
            }
            consumed[side] += 1024;
        }
        assert_eq!(consumed, [expected.len(); 2]);
    });
}
