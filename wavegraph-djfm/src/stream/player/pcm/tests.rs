use super::super::{BLOCK, FRAME, Format, LIMIT, Outcome, decoder, read_frame};
use fm1_fat32::Volume;
use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

fn chunk(tag: &[u8; 4], body: &[u8], big: bool) -> Vec<u8> {
    let size = u32::try_from(body.len()).expect("fixture");
    let mut data = tag.to_vec();
    data.extend(if big {
        size.to_be_bytes()
    } else {
        size.to_le_bytes()
    });
    data.extend(body);
    if size & 1 != 0 {
        data.push(0);
    }
    data
}

fn wave(bits: u16, samples: &[u8]) -> Vec<u8> {
    let stride = bits / 4;
    let mut fmt = vec![1, 0, 2, 0];
    fmt.extend(44100_u32.to_le_bytes());
    fmt.extend((44100 * u32::from(stride)).to_le_bytes());
    fmt.extend(stride.to_le_bytes());
    fmt.extend(bits.to_le_bytes());
    let mut body = b"WAVE".to_vec();
    body.extend(chunk(b"fmt ", &fmt, false));
    body.extend(chunk(b"JUNK", &[0xaa; 513], false));
    body.extend(chunk(b"data", samples, false));
    body.extend(chunk(b"LIST", b"INFO", false));
    chunk(b"RIFF", &body, false)
}

fn aiff(bits: u16, compression: Option<&[u8; 4]>, samples: &[u8]) -> Vec<u8> {
    // Declare a single 48 kHz frame, with three offset bytes before
    // its samples. Put COMM last to force a backward seek to SSND.
    let mut comm = vec![0, 2, 0, 0, 0, 1];
    comm.extend(bits.to_be_bytes());
    comm.extend([0x40, 0x0e, 0xbb, 0x80, 0, 0, 0, 0, 0, 0]);
    let mut body = if let Some(code) = compression {
        comm.extend(code);
        comm.extend([0, 0]);
        let mut body = b"AIFC".to_vec();
        body.extend(chunk(b"FVER", &0xa280_5140_u32.to_be_bytes(), true));
        body
    } else {
        b"AIFF".to_vec()
    };
    let mut sound = vec![0, 0, 0, 3, 0, 0, 0, 0, 1, 2, 3];
    sound.extend(samples);
    body.extend(chunk(b"SSND", &sound, true));
    body.extend(chunk(b"COMM", &comm, true));
    chunk(b"FORM", &body, true)
}

// Use the normal signature dispatch on FAT. Collect both planes before
// PCM16 conversion so all 24 source bits participate in the check.
fn read(data: &[u8]) -> (Vec<[i32; 2]>, Outcome) {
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
        let mut file = volume.open_file("TEST.BIN").await.expect("open");
        let mut codec = decoder();
        let mut track = None;
        let mut packet = [0; LIMIT + 2];
        let mut pcm = [[0; BLOCK]; 2];
        let mut frames = Vec::new();
        loop {
            let result = read_frame(
                &mut volume,
                &mut file,
                &mut packet,
                &mut codec,
                &mut None,
                &mut track,
                &mut pcm,
                false,
            )
            .await
            .expect("read");
            let Outcome::Frame(n) = result else {
                return (frames, result);
            };
            assert!((1..=FRAME).contains(&n));
            let stream = track.as_ref().expect("PCM");
            assert_eq!(stream.rate48, data.starts_with(b"FORM"));
            frames.extend((0..n).map(|i| [pcm[0][i], pcm[1][i]]));
        }
    })
}

#[test]
fn charge_only_loaded_decks_at_maximum_pitch() {
    use super::super::{PAIR_LIMIT, TOO_SLOW, load_notice};

    // At +8%, 833 ms/s fits alone or split across the decks. 834 does not.
    for deck in [0, 1] {
        let other = deck ^ 1;
        let mut cost = [0; 2];
        for solo in [679, 688, 711, 833] {
            cost[deck] = solo;
            assert_eq!(load_notice(cost, deck), None);
        }
        cost[deck] = 834;
        assert_eq!(load_notice(cost, deck), Some(TOO_SLOW));
        assert_eq!(load_notice(cost, other), Some(PAIR_LIMIT[deck]));
        assert_eq!(load_notice([690, 143], deck), None);
        assert_eq!(load_notice([690, 144], deck), Some(PAIR_LIMIT[other]));
        assert_eq!(load_notice([489; 2], deck), Some(PAIR_LIMIT[other]));
        assert_eq!(load_notice([679, 688], deck), Some(PAIR_LIMIT[other]));
        assert_eq!(load_notice([u16::MAX; 2], deck), Some(TOO_SLOW));
    }
}

fn long_aiff(code: Option<&[u8; 4]>) -> Vec<u8> {
    let samples = vec![0; 8 * FRAME * 6];
    let mut data = aiff(24, code, &samples);
    let comm = data.windows(4).position(|w| w == b"COMM").expect("COMM");
    let count = u32::try_from(8 * FRAME).expect("fixture");
    data[comm + 10..comm + 14].copy_from_slice(&count.to_be_bytes());
    data
}

#[test]
fn time_a_second_track_without_publishing_the_trial() {
    use super::super::{
        Controls, Estimate, Mutex, PAIR_LIMIT, Player, Queue, Reader, RefCell, TOO_SLOW, Trial,
        access,
    };

    // The fixture places COMM after the samples. Its backward seek and
    // the first packet must be outside both measured windows.
    let first = wave(24, &vec![0; 8 * FRAME * 6]);
    let second = long_aiff(None);
    let pair = [("A       WAV", &first), ("B       AIF", &second)];
    let files = pair.map(|(short, data)| FileSpec {
        short,
        name: "",
        long: false,
        data,
    });
    embassy_futures::block_on(async {
        let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
            .await
            .expect("mount");
        let a = volume.open_file("A.WAV").await.expect("A");
        let b = volume.open_file("B.AIF").await.expect("B");
        let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
        let [mut left, mut right] = [decoder(), decoder()];
        let [mut x, mut y] = [const { Estimate::EMPTY }; 2];
        let mut player = Player {
            readers: [
                Reader::new(&mut left, &pipes[0], &mut x),
                Reader::new(&mut right, &pipes[1], &mut y),
            ],
            pcm: &mut [[0; BLOCK]; 2],
            packet: &mut [0; LIMIT + 2],
            next: 0,
        };
        let mut controls = Controls::new();
        let mut trial = Trial::new();
        // The same AIFF can cost 666, 833, or 875 ms/s on different drives.
        for (ms, expected) in [(16, None), (20, None), (21, Some(TOO_SLOW))] {
            let mut ticks = 0;
            let solo = player
                .check_pair(
                    &mut volume,
                    &mut |f| f(&mut controls),
                    1,
                    b,
                    &mut trial,
                    || {
                        ticks += ms * 24_000;
                        ticks
                    },
                )
                .await
                .expect("solo");
            assert_eq!(solo, expected);
            assert!(player.readers.iter().all(|r| r.start.is_none()));
        }
        assert!(controls.load_usb(0));
        player.install(0, a, controls.decks[0].cue, [false; 2]);
        for _ in 0..6 {
            player
                .pump(&mut volume, &mut |f| f(&mut controls))
                .await
                .expect("prime A");
        }
        // Stale live timing cannot veto a new pairing.
        access(&pipes[0], |q| q.supply.ms[0] = u16::MAX);
        let pos = player.readers[0].cursor.expect("A cursor").position();

        // A takes 16 ms per packet at 44.1 kHz (612 ms/s). At 48 kHz
        // B adds 250 ms/s at 6 ms, or 208 at 5 ms. One slow window
        // is enough even if the live faders are all the way down.
        controls.decks[0].pitch = -80;
        controls.decks[1].pitch = -80;
        for (playing, delays, expected) in [
            (true, [16, 16], Some(PAIR_LIMIT[0])),
            (false, [16, 16], Some(PAIR_LIMIT[0])),
            (true, [21, 21], Some(TOO_SLOW)),
            (true, [6, 5], Some(PAIR_LIMIT[0])),
            (false, [5, 6], Some(PAIR_LIMIT[0])),
            (true, [5, 5], None),
        ] {
            controls.decks[0].playing = playing;
            let mut ticks = u32::MAX - 500_000;
            let mut calls = 0_usize;
            let clock = || {
                let ms = if calls < 12 {
                    16
                } else {
                    delays[(calls - 12) / 6]
                };
                calls += 1;
                ticks = ticks.wrapping_add(ms * 24_000);
                ticks
            };
            let result = player
                .check_pair(
                    &mut volume,
                    &mut |f| f(&mut controls),
                    1,
                    b,
                    &mut trial,
                    clock,
                )
                .await
                .expect("probe");
            assert_eq!(result, expected);
            assert_eq!(calls, 24);
            assert_eq!(player.readers[0].cursor.expect("A").position(), pos);
            assert_eq!(access(&pipes[0], |q| q.len), 6 * FRAME);
            assert_eq!(access(&pipes[1], |q| q.len), 0);
            assert!(player.readers[1].start.is_none());
            assert_eq!(controls.decks[0].playing, playing);
        }

        // The partner is below 100 ms at the fastest motor speed.
        // Let it regain a packet before touching the candidate.
        access(&pipes[0], |q| {
            q.first = 2 * FRAME;
            q.len = 4 * FRAME;
            q.position(2 * u32::try_from(FRAME).expect("two packets"));
        });
        let result = player
            .check_pair(
                &mut volume,
                &mut |f| f(&mut controls),
                1,
                b,
                &mut trial,
                || 0,
            )
            .await
            .expect("let A refill");
        assert_eq!(result, None);
        assert_eq!(access(&pipes[0], |q| q.len), 5 * FRAME);

        // A PLAY during the warm-up wins before another packet is read.
        let mut calls = 0;
        let result = player
            .check_pair(
                &mut volume,
                &mut |f| {
                    f(&mut controls);
                    controls.decks[1].playing = true;
                },
                1,
                b,
                &mut trial,
                || {
                    calls += 1;
                    0
                },
            )
            .await
            .expect("PLAY during LOAD");
        assert_eq!(result, Some("B PLAYING"));
        assert_eq!(calls, 0);
        assert!(player.readers[1].start.is_none());
    });
}

#[test]
fn mixed_loads_time_the_same_pair_in_either_order() {
    use super::super::{
        Controls, Estimate, Mutex, PAIR_LIMIT, Player, Queue, Reader, RefCell, Trial, aac,
        seek_tests,
    };

    // Two clock calls per packet, two windows per file. A window
    // takes three MP3 or PCM packets, four AAC packets, or one FLAC
    // block. Neither the filenames nor the live counters identify them.
    let aif = long_aiff(None);
    let aifc = long_aiff(Some(b"sowt"));
    let mp3 = seek_tests::mp3();
    let flac = seek_tests::stepped_flac();
    let quiet = seek_tests::quiet_intro_flac(24);
    let adts = aac::FIXTURE.repeat(2);
    let m4a = aac::test_movie();
    // A 14 ms AIFF packet at 48 kHz plus 6 ms of MP3 at 44.1 kHz
    // needs 812 ms/s. One more ms per MP3 packet brings it to 850.
    // Each run gives the packet count and delays in ms for a passing
    // and a failing mix. A completely constant FLAC stops skipping after
    // 32 extra packets, then times two blocks like any other file.
    for (a, b, runs) in [
        (&mp3, &aif, &[(6, [6, 7]), (6, [14; 2])][..]),
        (&aif, &mp3, &[(6, [14; 2]), (6, [6, 7])]),
        (&flac, &aifc, &[(34, [2, 32]), (6, [2, 14])]),
        // 24 constant blocks span 2.23 s, including the warm-up. The USB
        // estimate stays at 518 ms/s beside a 306 ms/s MP3. A 51 ms
        // read and decode of a dense block raises the FLAC cost to 549.
        (
            &quiet,
            &mp3,
            &[(23, [0; 2]), (2, [48, 51]), (1, [24; 2]), (6, [8; 2])],
        ),
        // With cheaper decoding the 8 KiB USB sample can still veto LOAD.
        (
            &quiet,
            &mp3,
            &[(23, [0; 2]), (2, [42; 2]), (1, [22, 24]), (6, [9; 2])],
        ),
        (&adts, &flac, &[(8, [2, 13]), (34, [2, 30])]),
        (&m4a, &mp3, &[(14, [2, 12])]),
        (&adts, &m4a, &[(16, [2, 12])]),
    ] {
        let files = [("A       BIN", a), ("B       BIN", b)].map(|(short, data)| FileSpec {
            short,
            name: "",
            long: false,
            data,
        });
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let pair = [
                volume.open_file("A.BIN").await.expect("A"),
                volume.open_file("B.BIN").await.expect("B"),
            ];
            for deck in [0, 1] {
                let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
                let [mut left, mut right] = [decoder(), decoder()];
                let [mut x, mut y] = [const { Estimate::EMPTY }; 2];
                let mut player = Player {
                    readers: [
                        Reader::new(&mut left, &pipes[0], &mut x),
                        Reader::new(&mut right, &pipes[1], &mut y),
                    ],
                    pcm: &mut [[0; BLOCK]; 2],
                    packet: &mut [0; LIMIT + 2],
                    next: 0,
                };
                let mut ctl = Controls::new();
                let other = deck ^ 1;
                assert!(ctl.load_usb(other));
                player.install(other, pair[other], ctl.decks[other].cue, [false; 2]);
                let mut trial = Trial::new();
                for (case, expected) in [(0, None), (1, Some(PAIR_LIMIT[other]))] {
                    let mut delays = runs
                        .iter()
                        .flat_map(|&(n, ms)| core::iter::repeat_n([0, ms[case]], n).flatten());
                    let mut ticks = 0;
                    let clock = || {
                        ticks += delays.next().expect("extra packet") * 24_000;
                        ticks
                    };
                    let result = player
                        .check_pair(
                            &mut volume,
                            &mut |f| f(&mut ctl),
                            deck,
                            pair[deck],
                            &mut trial,
                            clock,
                        )
                        .await
                        .expect("pair");
                    assert_eq!(delays.next(), None);
                    assert_eq!(result, expected);
                    assert!(player.readers[deck].start.is_none());
                    let cursor = player.readers[other].cursor.expect("partner");
                    assert_eq!(cursor.position(), 0);
                }
            }
        });
    }
}

#[test]
fn stereo_sample_order_and_sign_survive_both_container_byte_orders() {
    for (bits, samples, pair) in [
        (16, &[0x80, 0, 0x12, 0x34][..], [i32::MIN, 0x1234_0000]),
        (
            24,
            &[0xff, 0xff, 0xff, 0x12, 0x34, 0x56][..],
            [-256, 0x1234_5600],
        ),
    ] {
        let mut le = samples.to_vec();
        for value in le.chunks_exact_mut(usize::from(bits / 8)) {
            value.reverse();
        }
        for data in [
            wave(bits, &le),
            aiff(bits, None, samples),
            aiff(bits, Some(b"sowt"), &le),
        ] {
            let (frames, end) = read(&data);
            assert_eq!(frames, [pair]);
            assert!(matches!(end, Outcome::End));
        }
    }
}

#[test]
fn extensible_wave_requires_integer_pcm_subformat() {
    let samples = [1, 0, 0, 0, 0, 128];
    let plain = wave(24, &samples);
    let mut fmt = plain[20..36].to_vec();
    fmt[..2].copy_from_slice(&0xfffe_u16.to_le_bytes());
    fmt.extend([22, 0, 24, 0, 3, 0, 0, 0]);
    fmt.extend([1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    let mut body = b"WAVE".to_vec();
    body.extend(chunk(b"fmt ", &fmt, false));
    body.extend(chunk(b"data", &samples, false));
    let (frames, end) = read(&chunk(b"RIFF", &body, false));
    assert_eq!(frames, [[256, i32::MIN]]);
    assert!(matches!(end, Outcome::End));

    // The GUID begins after WAVE, the chunk header, and 24 format bytes.
    body[4 + 8 + 24] = 3;
    assert!(matches!(
        read(&chunk(b"RIFF", &body, false)).1,
        Outcome::Unsupported(Format::Encoding)
    ));
}

#[test]
fn final_partial_turn_stops_before_trailing_metadata() {
    let mut samples = vec![0; FRAME * 6];
    samples.extend([1, 0, 0, 0, 0, 0x80]);
    let (frames, end) = read(&wave(24, &samples));
    assert_eq!(frames.len(), FRAME + 1);
    assert_eq!(frames[FRAME], [256, i32::MIN]);
    assert!(matches!(end, Outcome::End));
}

#[test]
fn reject_high_rate_wav_aiff_and_aifc_before_emitting_samples() {
    // Doubling the rate increments the AIFF exponent without changing
    // its significand. Exercise both clock families at 2x and 4x.
    for base in [44_100_u16, 48_000] {
        for (multiple, exponent) in [(2, 15), (4, 16)] {
            let hz = u32::from(base) * multiple;
            let mut wav = wave(24, &[0; 6]);
            wav[24..28].copy_from_slice(&hz.to_le_bytes());
            wav[28..32].copy_from_slice(&(6 * hz).to_le_bytes());
            let (frames, end) = read(&wav);
            assert!(frames.is_empty());
            assert!(matches!(end, Outcome::Unsupported(Format::Rate(n)) if n == hz));

            for code in [None, Some(b"sowt")] {
                let mut data = aiff(16, code, &[0; 4]);
                let comm = data.windows(4).position(|w| w == b"COMM").expect("COMM");
                let start = comm + 8 + 9;
                data[start] = exponent;
                data[start + 1..start + 3].copy_from_slice(&base.to_be_bytes());
                let (frames, end) = read(&data);
                assert!(frames.is_empty());
                assert!(matches!(end, Outcome::Unsupported(Format::Rate(n)) if n == hz));
            }
        }
    }
}

#[test]
fn reject_stereo_96_khz_aiff_from_its_comm_header() {
    // A real 18-byte COMM payload. No SSND data is needed to reject it.
    let comm = [
        0x00, 0x02, 0x02, 0x4c, 0x25, 0x72, 0x00, 0x10, 0x40, 0x0f, 0xbb, 0x80, 0, 0, 0, 0, 0, 0,
    ];
    assert!(matches!(
        super::Stream::aiff(&comm, false),
        Err(Outcome::Unsupported(Format::Rate(96_000)))
    ));
}

#[test]
fn aiff_invalid_rate_fields_never_wrap_into_a_supported_rate() {
    let mut comm = [0; 18];
    comm[1] = 2;
    comm[7] = 16;
    comm[10..].fill(0xff);
    // Too small, rounding past u32::MAX, too large, and negative.
    for exponent in [0x3ffd_u16, 0x401e, 0x401f, 0xc00e] {
        comm[8..10].copy_from_slice(&exponent.to_be_bytes());
        assert!(matches!(
            super::Stream::aiff(&comm, false),
            Err(Outcome::Unsupported(Format::Rate(0)))
        ));
    }
}

#[test]
fn aiff_rate_rounding_distinguishes_noise_from_a_different_clock() {
    let mut data = aiff(16, None, &[0; 4]);
    let comm = data.windows(4).position(|w| w == b"COMM").expect("COMM");
    let start = comm + 8 + 10;
    for fraction in [0xbb7f_ffff_u32, 0xbb80_0001] {
        data[start..start + 4].copy_from_slice(&fraction.to_be_bytes());
        assert_eq!(read(&data).0.len(), 1);
    }
    for (bad, hz) in [
        (0xbb80_8000_u32, 48_001),
        (0xbb81_0000, 48_001),
        (0x5dc0_0000, 0),
    ] {
        data[start..start + 4].copy_from_slice(&bad.to_be_bytes());
        assert!(matches!(
            read(&data).1,
            Outcome::Unsupported(Format::Rate(n)) if n == hz
        ));
    }
}

#[test]
fn short_extents_and_unsupported_formats_fail_before_any_samples() {
    let mut truncated = wave(16, &[0; 4]);
    truncated.truncate(truncated.len() - 13);
    for data in [truncated, wave(16, &[0; 3]), aiff(24, None, &[0; 5])] {
        assert!(matches!(read(&data), (frames, Outcome::Failed) if frames.is_empty()));
    }
    let mut low_rate = wave(16, &[0; 4]);
    low_rate[24..28].copy_from_slice(&32000_u32.to_le_bytes());
    assert!(matches!(
        read(&low_rate).1,
        Outcome::Unsupported(Format::Rate(32_000))
    ));
    assert!(matches!(
        read(&aiff(16, Some(b"ulaw"), &[0; 4])).1,
        Outcome::Unsupported(Format::Encoding)
    ));
}
