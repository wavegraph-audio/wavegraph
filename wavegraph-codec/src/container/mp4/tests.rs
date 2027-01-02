use super::sample::descriptor;
use super::*;
use alloc::string::String;

fn atom(name: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = u32::try_from(payload.len())
        .expect("small fixture")
        .checked_add(8)
        .expect("box");
    let mut bytes = size.to_be_bytes().to_vec();
    bytes.extend(name);
    bytes.extend(payload);
    bytes
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|n| n.to_be_bytes()).collect()
}

fn track(kind: &[u8; 4], config: Vec<u8>, tables: &[u8]) -> Vec<u8> {
    let mut entry = [0; 28].to_vec();
    entry[16..20].copy_from_slice(&[0, 2, 0, 16]);
    entry[24..26].copy_from_slice(&44_100_u16.to_be_bytes());
    if kind == b"in24" {
        entry[9] = 1;
        entry.extend(words(&[1, 3, 6, 2]));
    }
    entry.extend(config);
    let mut descriptions = words(&[0, 1]);
    descriptions.extend(atom(kind, &entry));
    let mut body = atom(b"stsd", &descriptions);
    body.extend(tables);
    for name in [b"stbl", b"minf", b"mdia", b"trak"] {
        body = atom(name, &body);
    }
    body
}

#[derive(Default)]
struct Capture(Vec<(String, String)>);

impl Tags for Capture {
    fn text(&mut self, name: &str, value: &str) {
        self.0.push((name.into(), value.into()));
    }
}

// Make a disabled ALAC track precede an AAC track. Two variable-size
// samples share a chunk, then a second chunk skips a gap in mdat.
fn movie(first: u64, per_chunk: u32) -> Vec<u8> {
    let mut output = atom(b"mdat", b"aBB---ccc");
    let mut movie = track(b"alac", atom(b"alac", &[0; 28]), &[]);

    let mut offsets = words(&[0, 2]);
    offsets.extend(first.to_be_bytes());
    offsets.extend(14_u64.to_be_bytes());
    let mut tables = atom(b"co64", &offsets);
    tables.extend(atom(b"stsc", &words(&[0, 2, 1, per_chunk, 1, 2, 1, 1])));
    tables.extend(atom(b"stsz", &words(&[0, 0, 3, 1, 2, 3])));
    let mut es = [0, 0, 0, 0, 3, 22, 0, 1, 0, 4, 17, 0x40, 0x15].to_vec();
    es.extend([0; 11]);
    es.extend([5, 2, 0x12, 0x10]);
    movie.extend(track(b"mp4a", atom(b"esds", &es), &tables));

    let mut items = atom(b"tmpo", &atom(b"data", b"\0\0\0\x15\0\0\0\0\0\x7d"));
    let mut custom = atom(b"name", b"\0\0\0\0INITIALKEY");
    custom.extend(atom(b"data", b"\0\0\0\x01\0\0\0\0Am"));
    items.extend(atom(b"----", &custom));
    let mut meta = [0; 4].to_vec();
    meta.extend(atom(b"ilst", &items));
    movie.extend(atom(b"udta", &atom(b"meta", &meta)));
    output.extend(atom(b"moov", &movie));
    output
}

fn only_aac(codec: Codec, data: &[u8]) -> Result<AudioSpec> {
    if codec == Codec::Alac {
        return unsupported_error("disabled");
    }
    assert_eq!(data, [0x12, 0x10]);
    Ok(AudioSpec {
        rate: 44_100,
        channels: 2,
    })
}

#[test]
fn selected_track_uses_its_own_chunks_and_reports_display_tags() -> Result<()> {
    let file = movie(8, 2);
    let mut source = file.as_slice();
    let mut tags = Capture::default();
    let (codec, track) = open(&mut source, 0, &mut tags, only_aac)?;
    assert_eq!(codec, Codec::Aac);
    assert_eq!(
        tags.0,
        [
            ("BPM".into(), "125".into()),
            ("INITIALKEY".into(), "Am".into())
        ]
    );

    let mut reader = track.reader;
    let mut packet = Vec::new();
    // A failed read may not consume a size entry before the caller
    // retries the same packet. The first two lengths differ.
    assert_eq!(
        reader.next(&mut &[][..], &mut packet),
        Err(Error::UnexpectedEof)
    );
    for expected in [b"a".as_slice(), b"BB", b"ccc"] {
        assert_eq!(
            reader.next(&mut source, &mut packet)?,
            Some(Trim::default())
        );
        assert_eq!(packet, expected);
    }
    assert_eq!(reader.next(&mut source, &mut packet)?, None);
    Ok(())
}

#[test]
fn bounds_every_descriptor_chunk_and_packet() -> Result<()> {
    assert_eq!(descriptor(&[5, 0x80, 0x80, 0x80, 0x80, 0], 5), None);
    assert_eq!(descriptor(&[5, 2, 1], 5), None);
    assert_eq!(
        descriptor(&[5, 0x80, 0x80, 0x80, 1, 42], 5),
        Some(&[42][..])
    );

    for count in [0, 1, 3, u32::MAX] {
        let file = movie(8, count);
        assert!(open(&mut file.as_slice(), 0, &mut Capture::default(), only_aac).is_err());
    }
    for offset in [0, 17, u64::MAX] {
        let file = movie(offset, 2);
        let mut source = file.as_slice();
        let (_, mut track) = open(&mut source, 0, &mut Capture::default(), only_aac)?;
        assert!(track.reader.next(&mut source, &mut Vec::new()).is_err());
    }
    Ok(())
}

#[test]
fn index_budget_counts_spare_capacity_across_tables() -> Result<()> {
    // Reserve two extents but write just one. The spare slot remains
    // allocated and cannot also pay for a fragment location.
    let mut media = VecDeque::new();
    let mut fragments = VecDeque::<Fragment>::new();
    let mut budget = IndexBudget(2 * size_of::<Span>() + size_of::<Fragment>() - 1);
    budget.reserve(&mut media, 2, MAX_EXTENTS)?;
    media.push_back(Span { start: 0, end: 1 });
    assert_eq!(budget.reserve(&mut fragments, 1, MAX_EXTENTS), Err(LIMIT));
    assert_eq!(fragments.capacity(), 0);

    // Reusing the space already reserved for media costs no more bytes.
    budget.reserve(&mut media, 1, MAX_EXTENTS)?;
    media.push_back(Span { start: 1, end: 2 });
    assert_eq!(budget.reserve(&mut media, 1, 2), Err(LIMIT));
    Ok(())
}

#[test]
fn movie_counts_chunks_and_sizes_together() -> Result<()> {
    // Two variable-size packets occupy one chunk. Either table fits
    // the smaller budget alone, but the reader must retain both.
    let mut table = atom(b"stsz", &words(&[0, 0, 2, 1, 2]));
    table.extend(atom(b"stco", &words(&[0, 1, 8])));
    table.extend(atom(b"stsc", &words(&[0, 1, 1, 2, 1])));
    let span = Span {
        start: 0,
        end: u64::try_from(table.len()).map_err(|_| LIMIT)?,
    };
    let spec = AudioSpec {
        rate: 44_100,
        channels: 2,
    };
    let read = |bytes| Segment::read(&mut table.as_slice(), span, span, spec, IndexBudget(bytes));
    let needed = 2 * size_of::<u32>() + size_of::<Chunk>();
    assert!(matches!(read(needed - 1), Err(LIMIT)));
    let (segment, _) = read(needed)?;
    assert_eq!(segment.sizes, [1, 2]);
    assert_eq!(segment.chunks.len(), 1);
    Ok(())
}

#[test]
fn fragment_overrides_defaults_and_continues_after_a_variable_size_run() -> Result<()> {
    // A signed data offset of -8 relative to anchor 16 starts at byte
    // eight. The first run carries explicit sizes and the second inherits
    // a two-byte default, overriding trex's four-byte default.
    let mut track = atom(b"tfhd", &words(&[0x20010, 7, 2]));
    track.extend(atom(
        b"trun",
        &words(&[0x301, 2, 0xffff_fff8, 1024, 3, 1024, 1]),
    ));
    track.extend(atom(b"trun", &words(&[0, 2])));
    let bytes = atom(b"traf", &track);
    let fragment = Fragment {
        anchor: 16,
        body: Span {
            start: 0,
            end: u64::try_from(bytes.len()).map_err(|_| LIMIT)?,
        },
    };
    // Two explicit sizes and two chunks share one budget, even though
    // the second run inherits its sizes and needs no size table rows.
    let defaults = Defaults { id: 7, size: 4 };
    let needed = 2 * size_of::<u32>() + 2 * size_of::<Chunk>();
    assert!(matches!(
        fragment.samples(&mut bytes.as_slice(), defaults, IndexBudget(needed - 1)),
        Err(LIMIT)
    ));
    let segment = fragment.samples(&mut bytes.as_slice(), defaults, IndexBudget(needed))?;
    assert_eq!(segment.sizes, [3, 1]);
    assert_eq!(segment.chunks.len(), 2);
    assert_eq!(segment.chunks[0].offset, 8);
    assert_eq!(segment.chunks[1].offset, 12);
    assert_eq!(segment.chunks[1].fixed, 2);
    Ok(())
}

fn fixed_samples(kind: &[u8; 4], config: Vec<u8>, size: u32) -> Vec<u8> {
    let mut file = atom(b"mdat", b"abcdefghijkl");
    let mut table = atom(b"stsz", &words(&[0, size, 2]));
    table.extend(atom(b"stsc", &words(&[0, 1, 1, 2, 1])));
    table.extend(atom(b"stco", &words(&[0, 1, 8])));
    file.extend(atom(b"moov", &track(kind, config, &table)));
    file
}

#[test]
fn quicktime_pcm_batches_whole_frames_in_the_declared_byte_order() -> Result<()> {
    let spec = AudioSpec {
        rate: 44_100,
        channels: 2,
    };
    // A version-one in24 entry uses wave/enda to override the
    // byte order. Ignoring 0 swaps the high and low bytes of every
    // big-endian sample before the PCM16 quantizer sees it.
    for (endian, size, format) in [
        (0, 5, PcmFormat::S24Be),
        (0, 6, PcmFormat::S24Be),
        (1, 6, PcmFormat::S24Le),
    ] {
        let wave = atom(b"wave", &atom(b"enda", &[0, endian]));
        let file = fixed_samples(b"in24", wave, size);
        let mut source = file.as_slice();
        let (codec, mut track) = open(&mut source, 0, &mut Capture::default(), |_, _| Ok(spec))?;
        assert_eq!(codec, Codec::Pcm(spec, format));
        let mut packet = Vec::new();
        let result = track.reader.next(&mut source, &mut packet);
        if size == 5 {
            assert!(result.is_err());
        } else {
            assert_eq!(result?, Some(Trim::default()));
            assert_eq!(packet, b"abcdefghijkl");
            assert_eq!(track.reader.next(&mut source, &mut packet)?, None);
        }
    }
    Ok(())
}

#[test]
fn binary_tempos_preserve_fractional_values_and_signedness() -> Result<()> {
    let mut items = Vec::new();
    for (format, value) in [
        (21, 124_i16.to_be_bytes().to_vec()),
        (21, (-1_i16).to_be_bytes().to_vec()),
        (22, 150_u8.to_be_bytes().to_vec()),
        (23, 125.75_f32.to_be_bytes().to_vec()),
        (24, 127.125_f64.to_be_bytes().to_vec()),
    ] {
        let mut payload = words(&[format, 0]);
        payload.extend(value);
        items.extend(atom(b"tmpo", &atom(b"data", &payload)));
    }
    let mut meta = words(&[0]);
    meta.extend(atom(b"ilst", &items));
    let file = atom(b"meta", &meta);
    let parent = Span {
        start: 0,
        end: u64::try_from(file.len()).map_err(|_| LIMIT)?,
    };
    let mut tags = Capture::default();
    metadata::read(&mut file.as_slice(), parent, &mut tags)?;
    assert_eq!(
        tags.0,
        ["124", "150", "125.75", "127.125"].map(|value| ("BPM".into(), value.into()))
    );
    Ok(())
}

#[test]
fn mpeg_audio_and_flac_get_distinct_initialization_data() -> Result<()> {
    let spec = AudioSpec {
        rate: 44_100,
        channels: 2,
    };
    let mut flac = words(&[0, 0x8000_0022]);
    flac.extend([7; 34]);
    // The MP3 descriptor has no decoder-specific configuration.
    let mut mp3 = [0, 0, 0, 0, 3, 18, 0, 1, 0, 4, 13, 0x6b, 0x15].to_vec();
    mp3.extend([0; 11]);
    for (kind, config, expected) in [
        (b"mp4a", atom(b"esds", &mp3), Codec::Mp3(spec)),
        (b".mp3", Vec::new(), Codec::Mp3(spec)),
        (b"fLaC", atom(b"dfLa", &flac), Codec::Flac),
    ] {
        let file = fixed_samples(kind, config, 6);
        let (codec, track) = open(&mut file.as_slice(), 0, &mut Capture::default(), |_, _| {
            Ok(spec)
        })?;
        assert_eq!(codec, expected);
        if codec == Codec::Flac {
            assert_eq!(track.extra, [7; 34]);
        } else {
            assert!(track.extra.is_empty());
        }
    }
    Ok(())
}
