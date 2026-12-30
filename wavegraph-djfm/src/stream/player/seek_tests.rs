//! Synthetic source frames exercise the same FAT reader and PCM windows
//! used by the controller. No audio fixtures or writable media are needed.

use super::*;
use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};
use wavegraph_dj_core::Key;

#[test]
fn same_track_seek_keeps_overlapping_peaks_and_absolute_export_rows() {
    let mut q = Queue::new();
    for bin in 0..200 {
        q.trace.record(bin * LIVE_FRAMES, 0, 31);
    }
    q.trace.detail.append(&[19; 256], 800);
    q.restart_at(32 * LIVE_FRAMES);
    assert_eq!(q.len, 0);
    assert_eq!(q.trace.decoded(150), Some(31));
    assert!(q.trace.detail.ready());
    assert_eq!(q.trace.peak(100), Some(19));

    // A discontinuous decoder restart cannot bridge a gap with old PCM.
    // The absolute export rows still belong to this track until unload.
    q.restart_at(500 * LIVE_FRAMES);
    q.trace.record(500 * LIVE_FRAMES, 0, 0);
    assert_eq!(q.trace.decoded(499), None);
    assert_eq!(q.trace.decoded(500), Some(0));
    assert_eq!(q.trace.detail.peak(100), Some(19));
    q.reset();
    assert_eq!(q.trace.detail.peak(100), None);
    assert_eq!(q.trace.decoded(500), None);
}

#[test]
fn completed_reverse_fill_colors_a_stationary_export_without_extending_its_end() {
    let mut q = Queue::new();
    let edge = 64 * LIVE_FRAMES;
    let first = edge - 2 * LIVE_FRAMES;
    q.position(edge);
    q.trace.detail.append(&[31; 256], 256);
    q.feed(edge, 0, 31, &[[0; 2]; 64]);
    assert!(q.trace.detail.ready());
    let frame = (q.trace.detail.head - 1) * 588;
    let before = q.trace.window();
    let end = q.trace.end;
    assert_eq!(q.trace.display_peak(frame, -1), Some(0xff));

    // The first run lacks a spectrum. A later run of the same height
    // supplies it. Publish the new interval only once it is contiguous.
    q.backfill = Some(Backfill {
        first,
        next: first,
        edge,
    });
    for pos in (first..edge).step_by(64) {
        assert_eq!(q.trace.window(), before);
        assert_eq!(q.trace.display_peak(frame, -1), Some(0xff));
        let peak = if pos == first { 0xe7 } else { 0x67 };
        q.feed(pos, 0, peak, &[[0; 2]; 64]);
    }
    assert_eq!(q.trace.end, end);
    assert_ne!(q.trace.window(), before);
    assert_eq!(q.trace.display_peak(frame, -1), Some(0x7f));
}

#[test]
fn releasing_reverse_during_a_maximum_packet_keeps_the_forward_seam() {
    // Leave exactly BACK frames free. The decoder has a short run of
    // warmup and then needs a whole FLAC packet spanning the rear seam.
    let mut q = Queue::new();
    let first = 3072_u32;
    let edge = first + u32::try_from(BACK).expect("history");
    let head = edge + u32::try_from(BACK).expect("history");
    q.first = BACK + 17;
    q.position(head);
    q.history = BACK;
    q.len = BLOCK;
    q.backfill = Some(Backfill {
        next: first - 64,
        first,
        edge,
    });
    let sample = |i: u32| {
        let l = u16::try_from(i).expect("ramp").cast_signed();
        [l, l.wrapping_neg()]
    };
    let old_end = q.producer();
    for i in edge..old_end {
        let dest = (q.first + CAPACITY + usize::try_from(i).expect("frame")
            - usize::try_from(head).expect("frame"))
            % CAPACITY;
        q.pcm[dest] = sample(i);
    }
    let mut deck = Controls::new().decks[0];
    deck.usb = true;
    deck.usb_audio = State::Ready;
    deck.scrub = -1;
    let mut out = Window::SILENT;
    let mut packets = 0;
    for _ in 0..128 {
        if q.room() >= BLOCK {
            for _ in 0..BLOCK / 64 {
                let pos = q.decoder_end();
                let chunk = core::array::from_fn::<_, 64, _>(|i| {
                    sample(pos + u32::try_from(i).expect("chunk"))
                });
                q.feed(pos, 0, 1, &chunk);
                assert!(q.history + q.len <= CAPACITY);
                if pos == first {
                    q.pull(deck, &mut out);
                    // Resume while the packet is still being published.
                    // Moving forward can retire the original rear edge.
                    deck.scrub = 0;
                    deck.playing = true;
                    q.pull(deck, &mut out);
                }
            }
            packets += 1;
        }
        assert_eq!(q.pcm[q.first], sample(q.consumed));
        if q.consumed >= old_end + 128 {
            break;
        }
        q.pull(deck, &mut out);
        assert!(out.active() && !out.starved);
    }
    assert!(packets >= 2);
    assert!(q.backfill.is_none());
    assert!(q.consumed >= old_end + 128);
}

#[test]
fn releasing_reverse_can_recover_from_a_prior_forward_starvation() {
    // A drive stall set the forward preroll latch. Reverse then filled
    // most of the ring with history. The motor must free packet space
    // before waiting for more audio, even though it cannot advance yet.
    let mut q = Queue::new();
    q.position(30_000);
    q.history = CAPACITY - 2 * FRAME;
    q.len = 2 * FRAME;
    q.refilling = true;
    let mut deck = Controls::new().decks[0];
    deck.usb = true;
    deck.usb_audio = State::Ready;
    deck.playing = true;
    let mut out = Window::SILENT;
    q.pull(deck, &mut out);
    assert!(out.starved && !out.active());
    assert_eq!(q.consumed, 30_000);
    assert!(q.room() >= BLOCK);
    q.append(&[[7, -7]; BLOCK]);
    q.pull(deck, &mut out);
    assert!(out.active() && !out.starved);
    assert!(q.consumed > 30_000);
}

#[test]
fn repeatedly_cue_across_the_ring_boundary_without_moving_the_decoder() {
    let mut q = Queue::new();
    q.first = CAPACITY - 103;
    q.position(70_000);
    for i in 0..4800 {
        q.append(&[[i, -i]]);
    }
    let mut d = Controls::new().decks[0];
    d.usb = true;
    d.usb_audio = State::Ready;
    d.playing = true;
    let mut out = Window::SILENT;
    for _ in 0..10 {
        assert!(q.recall(70_101));
        assert_eq!(q.phase, 0);
        q.pull(d, &mut out);
        assert_eq!(
            &out.pcm[GUARD..GUARD + 4],
            &[[101, -101], [102, -102], [103, -103], [104, -104]]
        );
        assert_eq!(q.producer(), 74_800);
        assert_eq!(out.frame, q.consumed);
        assert!(q.recall(70_000));
        assert!(!q.recall(69_999));
        assert!(!q.recall(74_800));
        assert_eq!(q.consumed, 70_000);
    }
}

fn ramp() -> Vec<u8> {
    // The left sample counts frames modulo 65536. The right one
    // counts down. A channel swap or an early fold to mono now
    // breaks the same fixture that detects one-frame seek errors.
    let mut data = b"RIFF".to_vec();
    data.extend((36 + 4 * 40_000_u32).to_le_bytes());
    data.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    data.extend(44100_u32.to_le_bytes());
    data.extend((4 * 44100_u32).to_le_bytes());
    data.extend(b"\x04\0\x10\0data");
    data.extend((4 * 40_000_u32).to_le_bytes());
    for i in 0..40_000_u16 {
        data.extend(i.to_le_bytes());
        data.extend(i.wrapping_neg().to_le_bytes());
    }
    data
}

/// Each packet has zero granule lengths. Alternate two bitrates and
/// change padding so a guessed constant byte offset misses the sync.
pub(super) fn mp3() -> Vec<u8> {
    let mut data = Vec::new();
    for pair in 0..120 {
        for (tag, n) in [(0x10, 104), (0x22, 131)] {
            let at = data.len();
            data.resize(at + n, 0);
            data[at..at + 4].copy_from_slice(&[0xff, 0xfb, tag, 0]);
            // The 9-bit main_data_begin reaches its maximum of 511
            // bytes once eight packets have filled the bit reservoir.
            if pair >= 4 {
                data[at + 4..at + 6].copy_from_slice(&[0xff, 0x80]);
            }
        }
    }
    data
}

async fn prime(
    player: &mut Player<'_>,
    volume: &mut Volume<RamCard>,
    controls: &mut Controls,
    deck: usize,
) -> usize {
    let mut count = 0;
    let play = controls.decks[deck].playing;
    while matches!(
        controls.decks[deck].usb_audio,
        State::Loading | State::Seeking
    ) {
        assert!(count < 300);
        player
            .pump(volume, &mut |f| f(controls))
            .await
            .expect("read");
        count += 1;
        assert_eq!(controls.decks[deck].playing, play);
    }
    assert_eq!(controls.decks[deck].usb_audio, State::Ready);
    count
}

pub(super) fn stepped_flac() -> Vec<u8> {
    // RFC 9639 sections 8.2 and 9.1. Each stereo packet identifies its
    // 4096-sample interval by two opposite constant channel values.
    let mut data = b"fLaC\x80\0\0\x22".to_vec();
    data.extend([0x10, 0, 0x10, 0, 0, 0, 0, 0, 0, 0]);
    data.extend([0x0a, 0xc4, 0x42, 0xf0, 0, 6, 0, 0]);
    data.extend([0; 16]);
    for n in 0..96_u8 {
        let mut packet = [0xff, 0xf8, 0xc9, 0x18, n, 0, 0, 0, n + 1, 0, 0xff, !n];
        // Include header CRC-8 (section 9.1.8) before the packet CRC.
        // The outgoing high bit selects polynomial x^8 + x^2 + x + 1.
        let mut header = 0_u8;
        for byte in &packet[..5] {
            header ^= byte;
            for _ in 0..8 {
                header = (header << 1) ^ if header >= 128 { 7 } else { 0 };
            }
        }
        packet[5] = header;
        let mut crc = wavegraph_flac::Crc16Ansi::new(0);
        crc.process_buf_bytes(&packet);
        data.extend(packet);
        data.extend(crc.crc().to_be_bytes());
    }
    data
}

pub(super) fn quiet_intro_flac(intro: usize) -> Vec<u8> {
    // Preserve the constant intro and the next eight valid headers.
    // Replace the latter payloads with stereo verbatim subframes.
    let source = stepped_flac();
    let mut data = source[..42].to_vec();
    data[4] = 0;
    data.extend([0x81, 0, 0x80, 0]);
    data.resize(data.len() + 32_768, 0); // padding is not audio
    let frames = source[42..].as_chunks::<14>().0;
    let (constant, body) = frames.split_at(intro);
    for frame in constant {
        data.extend(frame);
    }
    for frame in &body[..8] {
        let at = data.len();
        data.extend(&frame[..6]);
        for _ in 0..2 {
            data.push(2);
            data.resize(data.len() + 8192, 0);
        }
        let mut crc = wavegraph_flac::Crc16Ansi::new(0);
        crc.process_buf_bytes(&data[at..]);
        data.extend(crc.crc().to_be_bytes());
    }
    let samples = (u32::try_from(intro).expect("fixture") + 8) * 4096;
    data[22..26].copy_from_slice(&samples.to_be_bytes());
    data
}

#[test]
fn held_reverse_uses_one_native_flac_packet_per_boundary_with_either_motor_state() {
    let data = stepped_flac();
    let files = [FileSpec {
        short: "STEP    FLA",
        name: "",
        long: false,
        data: &data,
    }];
    embassy_futures::block_on(async {
        let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
            .await
            .expect("mount");
        let mut a = decoder();
        let mut b = decoder();
        let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
        let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
        let mut player = Player {
            readers: [
                Reader::new(&mut a, &pipes[0], &mut first),
                Reader::new(&mut b, &pipes[1], &mut second),
            ],
            pcm: &mut [[0; BLOCK]; 2],
            packet: &mut [0; LIMIT + 2],
            next: 0,
        };
        let mut out = Window::SILENT;
        for (playing, platter) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut c = Controls::new();
            assert!(c.load_usb(0));
            let file = volume.open_file("STEP.FLA").await.expect("open");
            player.install(0, file, c.decks[0].cue, [false; 2]);
            prime(&mut player, &mut volume, &mut c, 0).await;
            // Put the back of the queue exactly on a packet boundary.
            let target = 80 * 4096 + u32::try_from(HISTORY).expect("history");
            c.decks[0].jump(u64::from(target));
            prime(&mut player, &mut volume, &mut c, 0).await;
            c.decks[0].playing = playing;
            let mut session = crate::session::Session::mix_ultra();
            let mut send = |c: &mut Controls, packet| {
                session.receive(c, crate::Status::default(), packet, 10);
            };
            if platter {
                send(&mut c, [9, 0x91, 8, 127]);
            } else {
                c.decks[0].scrub = -1;
            }
            let revision = c.decks[0].cue;
            let mut reads = 0;
            let mut position = i64::from(target) << 16;
            // Give USB one turn per ten DAC refills, about 29 ms.
            // 1440 blocks at 1.25x cover 56 packets. A wheel tick every
            // three blocks covers 37. Both exceed the 21 consecutive
            // packet cursors previously available with no cues pinned.
            for turn in 0..1440 {
                if platter && turn % 3 == 0 {
                    send(&mut c, [11, 0xb1, 10, 127]);
                }
                if turn % 10 == 0 {
                    reads += usize::from(
                        player
                            .pump(&mut volume, &mut |f| f(&mut c))
                            .await
                            .expect("read"),
                    );
                }
                let deck = c.decks[0];
                assert_eq!(
                    (deck.usb_audio, deck.playing, deck.cue),
                    (State::Ready, playing, revision)
                );
                access(&pipes[0], |q| {
                    let level = i16::try_from(q.consumed / 4096 + 1).expect("packet");
                    assert_eq!(q.pcm[q.first], [level, -level]);
                    q.pull(deck, &mut out);
                    assert!(out.active() && !out.starved);
                    let delta = i64::from(2 * out.step + out.change) * 64;
                    assert!(delta < 0, "reverse block {turn}");
                    position += delta;
                    assert_eq!((i64::from(q.consumed) << 16) + i64::from(q.phase), position);
                });
            }
            assert!(reads <= if platter { 41 } else { 60 }, "{reads} reads");
            if platter {
                send(&mut c, [8, 0x81, 8, 0]);
            } else {
                c.decks[0].scrub = 0;
            }
            access(&pipes[0], |q| {
                q.pull(c.decks[0], &mut out);
                assert_eq!(out.active(), playing);
                assert_eq!(out.step > 0, playing);
            });
            // Let the decoder catch the shortened PCM tail, then cross
            // several packet boundaries. Column 150 is 1.74 seconds ahead
            // at 44.1 kHz, well beyond either build's audio read-ahead.
            for _ in 0..180 {
                player
                    .pump(&mut volume, &mut |f| f(&mut c))
                    .await
                    .expect("resume");
                access(&pipes[0], |q| {
                    q.pull(c.decks[0], &mut out);
                    assert_eq!(out.active(), playing);
                    assert!(q.trace.peak(150).is_some_and(|v| v & 31 != 0));
                });
            }
        }

        // Reusing the same deck as an MPEG reader must discard all
        // packet cursors and restore the Layer III decoder workspace.
        assert!(matches!(player.readers[0].codec, Workspace::Flac(_)));
        player.readers[0].rewind(0);
        assert!(matches!(player.readers[0].codec, Workspace::Mp3(_)));
    });
}

#[test]
fn mp3_preroll_skips_analysis_until_the_last_complete_warmup_packet() {
    let pipe = Mutex::new(RefCell::new(Queue::new()));
    let packet = u32::try_from(FRAME).expect("packet");
    access(&pipe, |q| {
        q.decoder = Decoder::Mp3;
        q.position(3 * packet);
        q.backfill = Some(Backfill {
            next: 0,
            first: 2 * packet,
            edge: 3 * packet,
        });
    });
    let pcm = [[0; BLOCK]; 2];
    let mut calls = 0;
    for turn in 1..=2 {
        if access(&pipe, |q| q.prime_mp3()) {
            access(&pipe, Queue::advance_preroll);
        } else {
            publish(&pcm, FRAME, false, &pipe, 0, |_| {
                calls += 1;
                0
            });
        }
        assert_eq!(calls > 0, turn == 2);
        access(&pipe, |q| {
            assert_eq!(q.decoder_end(), turn * packet);
            assert_eq!(q.oldest(), 3 * packet);
            assert_eq!(q.producer(), 3 * packet);
        });
    }
}

#[test]
fn reverse_preroll_keeps_the_last_packet_and_any_partial_overlap() {
    let mut q = Queue::new();
    q.decoder = Decoder::Mp3;
    let packet = u32::try_from(FRAME).expect("packet");
    for gap in [0, 1, packet, 2 * packet - 1, 2 * packet, 2 * packet + 1] {
        q.backfill = Some(Backfill {
            next: 700,
            first: 700 + gap,
            edge: 700 + gap + packet,
        });
        assert_eq!(q.prime_mp3(), gap >= 2 * packet);
    }
    q.decoder = Decoder::Aac;
    assert!(!q.prime_mp3());
    q.decoder = Decoder::Flac;
    assert!(!q.prime_mp3());
}

#[test]
fn mp3_platter_restores_the_reservoir_before_extending_history() {
    let data = mp3();
    let files = [FileSpec {
        short: "VBR     MP3",
        name: "",
        long: false,
        data: &data,
    }];
    embassy_futures::block_on(async {
        let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
            .await
            .expect("mount");
        let [mut a, mut b] = [decoder(), decoder()];
        let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
        let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
        let mut player = Player {
            readers: [
                Reader::new(&mut a, &pipes[0], &mut first),
                Reader::new(&mut b, &pipes[1], &mut second),
            ],
            pcm: &mut [[0; BLOCK]; 2],
            packet: &mut [0; LIMIT + 2],
            next: 0,
        };
        let mut c = Controls::new();
        assert!(c.load_usb(0));
        let file = volume.open_file("VBR.MP3").await.expect("open");
        player.install(0, file, c.decks[0].cue, [false; 2]);
        prime(&mut player, &mut volume, &mut c, 0).await;

        // The bookmark after packet 15 is followed by seven packets
        // with at least 511 payload bytes, then one for synthesis.
        // Put the first needed sample exactly after packet 23.
        let packet = u32::try_from(FRAME).expect("packet");
        let start = 23 * packet;
        let edge = start + u32::try_from(BACK).expect("span");
        let target = edge + u32::try_from(HISTORY).expect("history");
        c.decks[0].jump(u64::from(target));
        prime(&mut player, &mut volume, &mut c, 0).await;
        let revision = c.decks[0].cue;
        c.decks[0].playing = true;
        let mut session = crate::session::Session::mix_ultra();
        session.receive(&mut c, crate::Status::default(), [9, 0x91, 8, 127], 10);
        session.receive(&mut c, crate::Status::default(), [11, 0xb1, 10, 127], 10);
        let mut out = Window::SILENT;
        access(&pipes[0], |q| q.pull(c.decks[0], &mut out));
        assert!(out.active());
        let count = 8 + BACK.div_ceil(FRAME);
        for turn in 1..=count {
            // This fixture decodes to silence. A priming turn can use
            // scratch in the tail but must leave both PCM heads alone.
            player.pcm[0][0] = 1;
            player.pcm[1][0] = 1;
            assert!(
                player
                    .pump(&mut volume, &mut |f| f(&mut c))
                    .await
                    .expect("reverse")
            );
            let expected = i32::from(turn < 8);
            assert_eq!(player.pcm[0][0], expected);
            assert_eq!(player.pcm[1][0], expected);
            access(&pipes[0], |q| {
                let decoded = 15 + u32::try_from(turn).expect("turn");
                assert_eq!(q.decoder_end(), decoded * packet);
                assert_eq!(q.oldest(), if turn == count { start } else { edge });
                assert_eq!(q.search_last(false), q.producer().checked_sub(1));
            });
            assert_eq!(c.decks[0].usb_audio, State::Ready);
            assert_eq!(c.decks[0].cue, revision);
        }
    });
}

#[test]
fn starved_mp3_restarts_before_the_next_flac_backspin_or_search() {
    let a = stepped_flac();
    let b = mp3();
    let files = [("STEP    FLA", &a), ("VBR     MP3", &b)].map(|(short, data)| FileSpec {
        short,
        name: "",
        long: false,
        data,
    });
    embassy_futures::block_on(async {
        let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
            .await
            .expect("mount");
        let [mut a, mut b] = [decoder(), decoder()];
        let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
        let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
        let mut player = Player {
            readers: [
                Reader::new(&mut a, &pipes[0], &mut first),
                Reader::new(&mut b, &pipes[1], &mut second),
            ],
            pcm: &mut [[0; BLOCK]; 2],
            packet: &mut [0; LIMIT + 2],
            next: 0,
        };
        let mut out = Window::SILENT;
        for search in [false, true] {
            player.clear();
            let mut c = Controls::new();
            for (i, name) in ["STEP.FLA", "VBR.MP3"].into_iter().enumerate() {
                assert!(c.load_usb(i));
                let file = volume.open_file(name).await.expect("track");
                player.install(i, file, c.decks[i].cue, [false; 2]);
                prime(&mut player, &mut volume, &mut c, i).await;
            }
            let target = 40 * 4096 + u32::try_from(HISTORY).expect("history");
            c.decks[0].jump(u64::from(target));
            prime(&mut player, &mut volume, &mut c, 0).await;
            c.decks[0].playing = true;
            c.decks[1].playing = true;
            c.decks[0].scrub = -1;

            // Withhold USB until A reaches its rear seam and B runs dry.
            // At unity, 160 DAC blocks exhaust even a full PCM ring.
            for _ in 0..160 {
                for (i, pipe) in pipes.iter().enumerate() {
                    access(pipe, |q| q.pull(c.decks[i], &mut out));
                }
            }
            assert!(out.starved);
            assert_eq!(access(&pipes[0], |q| q.history), 0);
            let stopped = access(&pipes[1], |q| q.consumed);
            if search {
                c.decks[0].scrub = 0;
                access(&pipes[0], |q| q.trace.detail.append(&[19; 256], 800));
                c.decks[0].jump(0);
            }
            player.next = 0;
            player.readers[0].deferred = 3;

            // B needs exactly three packets. Never skip ahead to compensate
            // for a missed block, and give A its pending turn immediately.
            for packet in 1..=3 {
                player
                    .pump(&mut volume, &mut |f| f(&mut c))
                    .await
                    .expect("MP3 refill");
                access(&pipes[1], |q| {
                    assert_eq!(q.consumed, stopped);
                    q.pull(c.decks[1], &mut out);
                    assert_eq!(out.starved, packet < 3);
                    assert_eq!(out.active(), packet == 3);
                });
            }
            assert!(access(&pipes[1], |q| q.consumed > stopped));
            player
                .pump(&mut volume, &mut |f| f(&mut c))
                .await
                .expect("FLAC refill");
            access(&pipes[0], |q| {
                if search {
                    assert_eq!(q.consumed, 0);
                    assert_eq!(q.trace.peak(100), Some(19));
                } else {
                    assert!(q.history > 0);
                }
            });
        }
    });
}

#[test]
fn flac_loops_from_the_first_packet_keep_live_peaks_and_the_mp3_partner() {
    let a = stepped_flac();
    let b = mp3();
    let files = [("STEP    FLA", &a), ("VBR     MP3", &b)].map(|(short, data)| FileSpec {
        short,
        name: "",
        long: false,
        data,
    });
    embassy_futures::block_on(async {
        let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
            .await
            .expect("mount");
        let [mut a, mut b] = [decoder(), decoder()];
        let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
        let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
        let mut player = Player {
            readers: [
                Reader::new(&mut a, &pipes[0], &mut first),
                Reader::new(&mut b, &pipes[1], &mut second),
            ],
            pcm: &mut [[0; BLOCK]; 2],
            packet: &mut [0; LIMIT + 2],
            next: 0,
        };
        let mut out = Window::SILENT;
        // A half beat leaves less than a FLAC packet free when the
        // reader first rewinds. Eight beats exceed the live peak ring.
        for (pad, length, turns) in [(2, 11_025, 350), (6, 176_400, 1560)] {
            player.clear();
            let mut c = Controls::new();
            for (i, name) in ["STEP.FLA", "VBR.MP3"].into_iter().enumerate() {
                assert!(c.load_usb(i));
                let file = volume.open_file(name).await.expect("track");
                player.install(i, file, c.decks[i].cue, [false; 2]);
                prime(&mut player, &mut volume, &mut c, i).await;
                c.set_bpm(i, 12_000);
                c.decks[i].playing = true;
            }
            c.decks[0].toggle_loop(pad, 0, false);
            if pad == 6 {
                c.decks[1].toggle_loop(4, 0, false);
            }
            let mut clock = 0_u64;
            for _ in 0..turns {
                player
                    .pump(&mut volume, &mut |f| f(&mut c))
                    .await
                    .expect("read");
                clock += 65_510 * 128;
                let frame = u32::try_from(clock >> 16).expect("test duration");
                for (i, pipe) in pipes.iter().enumerate() {
                    access(pipe, |q| {
                        if i == 0 {
                            let level = i16::try_from(q.consumed / 4096 + 1).expect("packet");
                            assert_eq!(q.pcm[q.first], [level, -level]);
                            assert!(q.trace.decoded(q.consumed / LIVE_FRAMES).is_some());
                        }
                        q.pull(c.decks[i], &mut out);
                        assert!(out.active() && !out.starved, "deck {i} at {frame}");
                        let expected = match i {
                            0 => frame % length,
                            _ if pad == 6 => frame % 44_100,
                            _ => frame,
                        };
                        assert_eq!(out.frame, expected);
                        assert_eq!(q.consumed + q.repeated, frame);
                    });
                }
            }
        }
    });
}

#[test]
fn loops_reuse_short_audio_and_stream_long_audio_without_losing_stereo_or_phase() {
    embassy_futures::block_on(async {
        for (hz, pad) in [(44_100_u32, 0), (48_000, 3)] {
            let mut data = ramp();
            data[24..28].copy_from_slice(&hz.to_le_bytes());
            data[28..32].copy_from_slice(&(4 * hz).to_le_bytes());
            let files = [FileSpec {
                short: "RAMP    WAV",
                name: "",
                long: false,
                data: &data,
            }];
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let mut a = decoder();
            let mut b = decoder();
            let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
            let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
            let mut player = Player {
                readers: [
                    Reader::new(&mut a, &pipes[0], &mut first),
                    Reader::new(&mut b, &pipes[1], &mut second),
                ],
                pcm: &mut [[0; BLOCK]; 2],
                packet: &mut [0; LIMIT + 2],
                next: 0,
            };
            let mut c = Controls::new();
            assert!(c.load_usb(0));
            let file = volume.open_file("RAMP.WAV").await.expect("open");
            player.install(0, file, c.decks[0].cue, [false; 2]);
            prime(&mut player, &mut volume, &mut c, 0).await;
            c.set_bpm(0, 12_000);
            let start = 4093_u32;
            c.decks[0].jump(u64::from(start));
            prime(&mut player, &mut volume, &mut c, 0).await;
            c.decks[0].playing = true;
            c.decks[0].pitch = 70;
            c.decks[0].toggle_loop(pad, u64::from(start), hz == 48_000);
            let length = if pad == 0 { 2756 } else { 24_000 };
            let mut target = start;
            let mut fraction = 0;
            let mut laps = 0;
            let mut window = Window::SILENT;
            let step = c.decks[0].source_step(hz == 48_000);
            // Exit a long loop after the next lap has already been
            // queued. No sample of that discarded head may be audible.
            let mut exited = false;
            for _ in 0..700 {
                if laps >= 2 && !exited && target + 4000 >= start + length {
                    access(&pipes[0], |q| {
                        assert_eq!(q.repeat.cached(), pad == 0);
                        assert_eq!(q.repeat.spliced_frames() != 0, pad != 0);
                    });
                    c.decks[0].toggle_loop(pad, u64::from(target), hz == 48_000);
                    exited = true;
                }
                player
                    .pump(&mut volume, &mut |f| f(&mut c))
                    .await
                    .expect("pump");
                access(&pipes[0], |q| {
                    q.pull(c.decks[0], &mut window);
                    assert!(window.active() && !window.starved);
                    assert_eq!(window.phase, fraction);
                    for n in 0..128_u32 {
                        let mut frame = target + n;
                        if !exited && frame >= start + length {
                            frame -= length;
                        }
                        let sample = i16::try_from(frame).expect("positive ramp");
                        assert_eq!(
                            window.pcm[GUARD + usize::try_from(n).expect("one block")],
                            [sample, -sample],
                            "at {target} + {n}"
                        );
                    }
                    fraction += step * 128;
                    target += u32::try_from(fraction >> 16).expect("forward");
                    fraction &= 65535;
                    if !exited && target >= start + length {
                        target -= length;
                        laps += 1;
                    }
                    assert_eq!(window.frame, target);
                    assert!(q.len + q.history <= CAPACITY);
                });
                if exited && target > start + length + 2000 {
                    break;
                }
            }
            assert!(exited && target > start + length + 2000);
        }
    });
}

#[test]
fn pcm_seeks_preserve_antiphase_at_both_supported_rates() {
    use crate::audio::{Block, Mixer, Storage};
    use wavegraph_fm1_core::{AudioBlock, Render};

    embassy_futures::block_on(async {
        for hz in [44_100_u32, 48_000] {
            let mut data = ramp();
            data[24..28].copy_from_slice(&hz.to_le_bytes());
            data[28..32].copy_from_slice(&(4 * hz).to_le_bytes());
            let files = [FileSpec {
                short: "RAMP    WAV",
                name: "",
                long: false,
                data: &data,
            }];
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let mut a = decoder();
            let mut b = decoder();
            let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
            let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
            let mut player = Player {
                readers: [
                    Reader::new(&mut a, &pipes[0], &mut first),
                    Reader::new(&mut b, &pipes[1], &mut second),
                ],
                pcm: &mut [[0; BLOCK]; 2],
                packet: &mut [0; LIMIT + 2],
                next: 0,
            };
            let mut c = Controls::new();
            assert!(c.load_usb(0));
            let file = volume.open_file("RAMP.WAV").await.expect("open");
            player.install(0, file, c.decks[0].cue, [false; 2]);
            prime(&mut player, &mut volume, &mut c, 0).await;

            // Both clocks use source frame positions without a filter delay.
            for target in [9400_u16, 321, 6200] {
                c.decks[0].jump(u64::from(target));
                prime(&mut player, &mut volume, &mut c, 0).await;
                access(&pipes[0], |q| {
                    assert_eq!(q.trace.frames, 40_000);
                    assert_eq!(q.trace.rate48, hz == 48_000);
                    assert_eq!(q.consumed, u32::from(target));
                    let left = target.cast_signed();
                    assert_eq!(q.pcm[q.first], [left, left.wrapping_neg()]);
                });
            }

            // The last seek points into a positive left ramp, away
            // from either rail. Test the actual DAC handoff after the
            // gain ramp, across many fractional phases. Rounding in
            // the interpolator and mixer can move the last bits.
            let mut mixer = Mixer::new(Box::leak(Box::new(Storage::new())));
            let mut block = Block::new();
            block.settings[0] = c.decks[0];
            block.settings[0].playing = true;
            let mut output = [[0; 2]; OUTPUT_FRAMES];
            for turn in 0..3 {
                access(&pipes[0], |q| q.pull(block.settings[0], &mut block.usb[0]));
                mixer.render(128 * turn, &mut block);
                block.write(&mut output);
                for [left, right] in &output[64..] {
                    assert!(*left > 0 && *right < 0);
                    assert!((left + right).abs() <= 4, "{left}, {right}");
                }
            }
        }
    });
}

#[test]
fn seek_both_formats_reprime_only_the_requested_strip_and_pin_cues() {
    let a = ramp();
    let b = mp3();
    let files = [("RAMP    WAV", &a), ("VBR     MP3", &b)].map(|(short, data)| FileSpec {
        short,
        name: "",
        long: false,
        data,
    });
    embassy_futures::block_on(async {
        let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
            .await
            .expect("mount");
        let mut a = decoder();
        let mut b = decoder();
        let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
        let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
        let mut player = Player {
            readers: [
                Reader::new(&mut a, &pipes[0], &mut first),
                Reader::new(&mut b, &pipes[1], &mut second),
            ],
            pcm: &mut [[0; BLOCK]; 2],
            packet: &mut [0; LIMIT + 2],
            next: 0,
        };
        let mut controls = Controls::new();
        for (i, name) in ["RAMP.WAV", "VBR.MP3"].into_iter().enumerate() {
            assert!(controls.load_usb(i));
            let file = volume.open_file(name).await.expect("track");
            player.install(i, file, controls.decks[i].cue, [false; 2]);
            prime(&mut player, &mut volume, &mut controls, i).await;
        }

        // Start a rolling WAV recall far ahead, then reverse into a
        // different packet. The next paused return must be exact too.
        let mut out = Window::SILENT;
        for target in [35_171_u16, 1234, 31_887] {
            controls.decks[0].jump(u64::from(target));
            controls.decks[0].playing = true;
            prime(&mut player, &mut volume, &mut controls, 0).await;
            access(&pipes[0], |q| {
                q.pull(controls.decks[0], &mut out);
                let left = target.cast_signed();
                assert_eq!(out.pcm[GUARD], [left, left.wrapping_neg()]);
                assert_eq!(q.trace.frames, 40_000);
            });
            controls.decks[0].playing = false;
            controls.decks[0].jump(u64::from(target));
            assert!(prime(&mut player, &mut volume, &mut controls, 0).await <= 2);
            access(&pipes[0], |q| q.pull(controls.decks[0], &mut out));
            assert!(!out.active());
            assert_eq!(out.frame, u32::from(target));
        }

        // Cross two VBR packet boundaries toward a distant saved cue.
        // The first identifies the restarted stream. The next must feed
        // only its reservoir, without exposing PCM or bridging old peaks.
        let target = 245_321_u32;
        controls.decks[1].jump(u64::from(target));
        let mut advanced = 0;
        for _ in 0..6 {
            let before = access(&pipes[1], |q| q.decoder_end());
            player.pcm[0][0] = 1;
            player
                .pump(&mut volume, &mut |f| f(&mut controls))
                .await
                .expect("cold cue");
            let end = access(&pipes[1], |q| q.decoder_end());
            if before != end {
                advanced += 1;
                assert_eq!(end, before + u32::try_from(FRAME).expect("packet"));
                if advanced == 2 {
                    assert_eq!(player.pcm[0][0], 1);
                    break;
                }
            }
        }
        assert_eq!(advanced, 2);
        access(&pipes[1], |q| {
            assert_eq!((q.len, q.history, q.trace.end), (0, 0, 0));
            q.pull(controls.decks[1], &mut out);
            assert!(!out.active());
            assert_eq!((out.frame, out.seconds), (target, target / 44_100));
        });

        // Replace the request while the decoder is still scanning.

        // Record a pad after enough packets to require decoder warmup.
        // Move far enough that only its pinned cursor can recall it in
        // fewer than 30 packets. The neighbor stays exactly in place.
        const MARK: u32 = 125_251;
        controls.decks[1].jump(u64::from(MARK));
        prime(&mut player, &mut volume, &mut controls, 1).await;
        access(&pipes[1], |q| {
            assert_eq!(q.consumed, MARK);
            assert_eq!(q.history, HISTORY);
            assert_eq!(q.trace.peak(-170), Some(0));
        });
        assert_eq!(
            controls.cues[1].press(Key::Pad(7), false, u64::from(MARK)),
            None
        );
        controls.decks[1].jump(245_321);
        prime(&mut player, &mut volume, &mut controls, 1).await;
        controls.decks[1].jump(u64::from(MARK));
        controls.decks[1].playing = true;
        assert!(prime(&mut player, &mut volume, &mut controls, 1).await < 30);
        access(&pipes[1], |q| {
            assert_eq!(q.consumed, MARK);
            assert_eq!(q.history, HISTORY);
        });
        assert_eq!(access(&pipes[0], |q| q.consumed), 31_887);

        // A long burst can wrap the revision while the drive is busy.
        // Repeating the original target must not leave a primed deck
        // stuck in Seeking or consume a frame of the neighbor.
        for _ in 0..=u8::MAX {
            controls.decks[0].jump(31_887);
        }
        prime(&mut player, &mut volume, &mut controls, 0).await;
        assert_eq!(controls.decks[0].usb_audio, State::Ready);
        assert_eq!(access(&pipes[1], |q| q.consumed), MARK);

        // Hold the reverse key across multiple history boundaries,
        // servicing one packet per DAC job. The head must traverse
        // the ramp without a jump, a SEEK state, or a lost ANLZ row.
        controls.decks[0].scrub = -1;
        let revision = controls.decks[0].cue;
        access(&pipes[0], |q| {
            q.trace.detail.first = 0;
            q.trace.detail.end = 0;
            q.trace.detail.append(&[23; 256], 256);
            q.trace.overview[12] = 255;
        });
        for turn in 0..90 {
            player
                .pump(&mut volume, &mut |f| f(&mut controls))
                .await
                .expect("reverse");
            let deck = controls.decks[0];
            assert_eq!(deck.usb_audio, State::Ready);
            assert_eq!(deck.cue, revision);
            access(&pipes[0], |q| {
                let left = u16::try_from(q.consumed).expect("ramp").cast_signed();
                assert_eq!(q.pcm[q.first], [left, left.wrapping_neg()]);
                q.pull(deck, &mut out);
                assert!(out.active() && out.step < 0, "reverse block {turn}");
                assert!(q.trace.detail.ready());
                assert_eq!(q.trace.overview[12], 255);
                assert!(q.history + q.len <= CAPACITY);
            });
        }
        assert_eq!(access(&pipes[1], |q| q.consumed), MARK);
        controls.decks[0].scrub = 0;
        // A buffered recall is still relative to the audible arc even
        // when the decoder trails it. Resume forward from that sample.
        let current = access(&pipes[0], |q| q.consumed);
        controls.decks[0].jump(u64::from(current));
        prime(&mut player, &mut volume, &mut controls, 0).await;
        access(&pipes[0], |q| {
            assert_eq!(q.consumed, current);
            assert!(q.history <= HISTORY);
        });

        // Play A and grab its platter with the Mix Ultra. With USB
        // stalled, twenty 320-frame ticks outrun the retained history.
        let mut session = crate::session::Session::mix_ultra();
        let mut send = |c: &mut Controls, packet| {
            session.receive(c, crate::Status::default(), packet, 10);
        };
        controls.decks[0].playing = true;
        send(&mut controls, [9, 0x91, 8, 127]);
        assert!(controls.decks[0].hold);
        let edge = access(&pipes[0], |q| {
            q.consumed - u32::try_from(q.history).expect("history")
        });
        for _ in 0..20 {
            send(&mut controls, [11, 0xb1, 10, 127]);
            access(&pipes[0], |q| {
                for _ in 0..3 {
                    q.pull(controls.decks[0], &mut out);
                }
            });
        }
        assert_eq!(access(&pipes[0], |q| q.consumed), edge);
        // A late read must prepend PCM, never jump or clear the lane.
        let revision = controls.decks[0].cue;
        for _ in 0..24 {
            player
                .pump(&mut volume, &mut |f| f(&mut controls))
                .await
                .expect("backspin");
            assert_eq!(controls.decks[0].usb_audio, State::Ready);
            assert_eq!(controls.decks[0].cue, revision);
            if access(&pipes[0], |q| q.history != 0) {
                break;
            }
        }
        assert!(controls.decks[0].hold && controls.decks[0].playing);
        access(&pipes[0], |q| {
            assert_eq!(q.consumed, edge);
            assert!(q.history > 0);
            for _ in 0..3 {
                q.pull(controls.decks[0], &mut out);
            }
            assert!((1..=349).contains(&(edge - q.consumed)));
            assert!(q.trace.detail.ready());
        });

        // One signed top tick every 8.7 ms crosses several packet
        // boundaries. Every DAC window must remain audible and play
        // exactly the source samples that were under the touched hand.
        let from = access(&pipes[0], |q| q.consumed);
        for block in 0..81 {
            if block % 3 == 0 {
                send(&mut controls, [11, 0xb1, 10, 127]);
            }
            player
                .pump(&mut volume, &mut |f| f(&mut controls))
                .await
                .expect("moving platter");
            let deck = controls.decks[0];
            assert_eq!((deck.usb_audio, deck.cue), (State::Ready, revision));
            assert!(deck.playing && deck.hold);
            access(&pipes[0], |q| {
                let at = q.consumed;
                let left = u16::try_from(at).expect("ramp").cast_signed();
                assert_eq!(q.pcm[q.first], [left, left.wrapping_neg()]);
                q.pull(deck, &mut out);
                assert!(out.active() && !out.starved && q.consumed < at);
                assert!(q.trace.detail.ready());
                assert_eq!(q.trace.overview[12], 255);
            });
        }
        // 27 ticks * 1.8 s * 44,100 Hz / 248 ticks per revolution.
        assert!((8642..=8643).contains(&(from - access(&pipes[0], |q| q.consumed))));
        send(&mut controls, [8, 0x81, 8, 0]);
        assert!(controls.decks[0].playing && !controls.decks[0].hold);
        access(&pipes[0], |q| {
            let at = q.consumed;
            q.pull(controls.decks[0], &mut out);
            assert!(q.consumed > at);
        });
        assert_eq!(access(&pipes[1], |q| q.consumed), MARK);
        controls.decks[0].playing = false;

        // MP3 duration is unknown on first traversal. Searching beyond
        // the last frame discovers the length and returns paused at zero.
        controls.decks[1].jump(300_000);
        for _ in 0..200 {
            player
                .pump(&mut volume, &mut |f| f(&mut controls))
                .await
                .expect("scan");
            if !controls.decks[1].playing && controls.decks[1].usb_audio == State::Ready {
                break;
            }
        }
        assert!(!controls.decks[1].playing);
        assert_eq!(controls.decks[1].usb_audio, State::Ready);
        assert_eq!(
            access(&pipes[1], |q| (q.consumed, q.trace.frames)),
            (0, 240 * 1152)
        );
    });
}
