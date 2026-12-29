//! Mixed 44.1 and 48 kHz streams. Exercise actual FAT cursors, cache
//! policy and player. Model only the controller's single-use successor.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Bounded synthetic disk and track sizes."
)]
use super::*;
use crate::stream::pcm_tests::{PACKETS, Track, play};
use Track::{Aiff, Flac, Mp3, Wav};
use embassy_futures::{
    block_on,
    select::{Either, select},
};
use fm1_fat32::Volume;
use sdmmc_async::testing::RamCard;

fn be(n: usize) -> [u8; 4] {
    u32::try_from(n).expect("fixture size").to_be_bytes()
}
fn le(n: usize) -> [u8; 4] {
    u32::try_from(n).expect("fixture size").to_le_bytes()
}

const FRAMES: usize = 1152;
const RATES: [u16; 2] = [44_100, 48_000];

// RFC 9639 sections 8.2 and 9.1-9.3. Use one verbatim channel and
// one constant channel. At about 2.3 KiB per packet, the decoder often
// switches decks partway through a 4 KiB run.
fn flac(i: usize) -> Vec<u8> {
    let mut data = b"fLaC\x80\0\0\x22".to_vec();
    data.extend([0x04, 0x80, 0x04, 0x80, 0, 0, 0, 0, 0, 0]);
    // STREAMINFO packs rate, channels minus one, bits minus one, and
    // sample count into 20, 3, 5, and 36 bits respectively.
    let count = u64::try_from(FRAMES * PACKETS).expect("short fixture");
    let info = (u64::from(RATES[i]) << 44) | (1 << 41) | (15 << 36) | count;
    data.extend(info.to_be_bytes());
    data.extend([0; 16]);
    for frame in 0..PACKETS {
        let at = data.len();
        // Fixed blocks of 1152 frames with a UTF-8 coded frame number.
        data.extend([0xff, 0xf8, 0x30, 0x18]);
        let number = char::from(u8::try_from(frame).expect("fixture packet"));
        data.extend(number.encode_utf8(&mut [0; 4]).as_bytes());
        let mut crc = 0_u8;
        for byte in &data[at..] {
            crc ^= byte;
            for _ in 0..8 {
                crc = (crc << 1) ^ if crc >= 128 { 7 } else { 0 };
            }
        }
        data.extend([crc, 2]);
        for j in 0..FRAMES {
            data.extend(Flac.sample(frame * FRAMES + j, i)[0].to_be_bytes());
        }
        data.extend([0; 3]);
        let mut crc = wavegraph_flac::Crc16Ansi::new(0);
        crc.process_buf_bytes(&data[at..]);
        data.extend(crc.crc().to_be_bytes());
    }
    data
}

fn track(i: usize, source: Track) -> Vec<u8> {
    let n = FRAMES * PACKETS;
    let bits = match source {
        Mp3 => {
            let mut packet = [0; 417];
            packet[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
            return packet.repeat(PACKETS);
        }
        Flac => return flac(i),
        Wav => {
            let rate = usize::from(RATES[i]);
            let mut v = b"RIFF".to_vec();
            v.extend(le(n * 4 + 36));
            v.extend(b"WAVEfmt ");
            v.extend(le(16));
            v.extend([1, 0, 2, 0]);
            v.extend(le(rate));
            v.extend(le(rate * 4));
            v.extend([4, 0, 16, 0]);
            v.extend(b"data");
            v.extend(le(n * 4));
            for j in 0..n {
                v.extend(Wav.sample(j, i).into_iter().flat_map(i16::to_le_bytes));
            }
            return v;
        }
        Aiff(bits) => bits,
    };
    let len = n * (usize::from(bits) / 4);
    let mut v = b"FORM".to_vec();
    v.extend(be(len + 46));
    v.extend(b"AIFFCOMM");
    v.extend(be(18));
    v.extend([0, 2]);
    v.extend(be(n));
    v.extend(bits.to_be_bytes());
    v.extend([0x40, 0x0e]);
    v.extend(RATES[i].to_be_bytes());
    v.extend([0; 6]);
    v.extend(b"SSND");
    v.extend(be(len + 8));
    v.extend([0; 8]);
    for j in 0..n {
        for s in source.sample(j, i) {
            v.extend(s.to_be_bytes());
            if bits == 24 {
                v.push(0xd9);
            }
        }
    }
    v
}

fn image(sources: [Track; 2], cluster: u8, base: usize, fragmented: bool) -> RamCard {
    let tracks = [track(0, sources[0]), track(1, sources[1])];
    let size = usize::from(cluster) * 512;
    let span = tracks
        .iter()
        .map(|t| t.len().div_ceil(size))
        .max()
        .expect("two tracks");
    let total = base + (2 * span + 1) * usize::from(cluster);
    let mut disk = vec![0; total * 512];
    disk[11..13].copy_from_slice(&512u16.to_le_bytes());
    disk[13] = cluster;
    disk[14] = 32;
    disk[16] = 1;
    disk[32..36].copy_from_slice(&le(total));
    disk[36..40].copy_from_slice(&le(base - 32));
    disk[44] = 2;
    disk[66] = 0x29;
    disk[67] = 1;
    disk[510..512].copy_from_slice(&[0x55, 0xaa]);
    let end = 0x0fff_ffff;
    disk[32 * 512 + 8..32 * 512 + 12].copy_from_slice(&le(end));
    for (i, t) in tracks.iter().enumerate() {
        let cluster_id = |j: usize| 3 + if fragmented { j * 2 + i } else { i * span + j };
        let root = base * 512 + i * 32;
        // The player identifies the codec from the file header.
        let name = [b"A       BIN", b"B       BIN"][i];
        disk[root..root + 11].copy_from_slice(name);
        disk[root + 11] = 32;
        disk[root + 26..root + 28].copy_from_slice(&le(cluster_id(0))[..2]);
        disk[root + 28..root + 32].copy_from_slice(&le(t.len()));
        for (j, payload) in t.chunks(size).enumerate() {
            let id = cluster_id(j);
            let next = if j + 1 == t.len().div_ceil(size) {
                end
            } else {
                cluster_id(j + 1)
            };
            let fat = 32 * 512 + 4 * id;
            disk[fat..fat + 4].copy_from_slice(&le(next));
            let data = base * 512 + (id - 2) * size;
            disk[data..data + payload.len()].copy_from_slice(payload);
        }
    }
    RamCard::new(disk)
}

#[derive(Default, Debug, Eq, PartialEq)]
struct Stats {
    reads: usize,
    sectors: usize,
    pairs: usize,
    hits: usize,
    frames: [usize; 2],
    capped: usize,
}
impl Stats {
    fn fetch(&mut self, card: &RamCard, block: u32, dst: &mut [Sector]) {
        self.reads += 1;
        self.sectors += dst.len();
        let off = block as usize * 512;
        let len = dst.len() * 512;
        dst.as_flattened_mut()
            .copy_from_slice(&card.image()[off..off + len]);
    }
}

fn run(mut card: RamCard, sources: [Track; 2], hints: bool, chain: bool) -> Stats {
    let x = Exchange::default();
    let mut stats = Stats::default();
    let client = async {
        let mut v = Volume::mount(x.open().await).await.expect("mount");
        let a = v.open_file("A.BIN").await.expect("first track");
        let b = v.open_file("B.BIN").await.expect("second track");
        x.action.set("AUDIO");
        play(&mut v, [a, b], hints.then_some(&x.pcm), sources).await
    };
    let port = async {
        let mut s = Server::default();
        let mut buf = ReadBuffer::new();
        s.attach(&x, &mut card, &mut buf.sectors[0])
            .await
            .expect("attach test card");
        let mut stage = [[0; 512]; 8];
        let mut key = None;
        loop {
            s.requested(&x).await;
            if chain && let Some(p) = s.ahead(&x, &buf) {
                if key == Some(p.block) {
                    key = None;
                    buf.run(p.victim).copy_from_slice(&stage);
                    stats.hits += 1;
                    s.install(&mut buf, &p);
                } else if let Some(next) = p.next {
                    s.begin_pair(&mut buf, &p);
                    embassy_futures::yield_now().await;
                    stats.fetch(&card, p.block, buf.run(p.victim));
                    s.publish_first(&x, p.block, &buf.run(p.victim)[0]);
                    embassy_futures::yield_now().await;
                    stats.fetch(&card, next, &mut stage);
                    stats.pairs += 1;
                    key = Some(next);
                    s.install(&mut buf, &p);
                    continue;
                }
            }
            s.transfer(&x, &mut buf, async |lba, dst| {
                key = None;
                embassy_futures::yield_now().await;
                stats.fetch(&card, lba, dst);
                Ok::<_, Infallible>(())
            })
            .await
            .expect("serve sector");
        }
    };
    // One yield per physical command. A frozen clock isolates the
    // handoff-count cap from the separate 250 us elapsed-time cap.
    let mut capped = 0;
    let Either::Second(frames) = block_on(async {
        let mut session = core::pin::pin!(select(port, client));
        core::future::poll_fn(|cx| {
            let r = x.poll_audio(session.as_mut(), cx, || 0);
            if r.is_pending() && x.audio_posted.get() {
                capped += 1;
            }
            r
        })
        .await
    });
    stats.capped = capped;
    stats.frames = frames;
    stats
}

#[test]
fn compare_pcm_traffic() {
    for (pair, n, start, frag) in [
        ([Aiff(16); 2], 64, 64, false),
        ([Aiff(16); 2], 32, 64, true),
        ([Aiff(16); 2], 32, 67, true),
        ([Aiff(16); 2], 8, 64, false),
        ([Aiff(24); 2], 64, 64, false),
        ([Aiff(16), Aiff(24)], 32, 64, true),
        ([Mp3, Aiff(16)], 64, 64, false),
        ([Wav; 2], 64, 64, false),
    ] {
        let replay = |hints, chain| run(image(pair, n, start, frag), pair, hints, chain);
        let before = replay(false, false);
        // Leave the planner active but withhold the packet range. Guessing
        // from sequential sectors alone would issue an extra READ(10).
        let unhinted = replay(false, true);
        assert_eq!(unhinted.pairs, 0, "no chained reads without a PCM hint");
        assert_eq!(unhinted, before);
        let after = replay(true, true);
        println!("{pair:?} cluster {n} start {start} fragmented {frag} {before:?} -> {after:?}");
        assert_eq!(before.frames, after.frames);
        assert!(after.reads <= before.reads);
        assert!(after.sectors <= before.sectors);
        assert!(after.capped < before.capped);
        assert_eq!(after.pairs, after.hits, "every successor must be used");
        if n >= 16 {
            assert!(after.pairs > 0, "exercise real PCM chaining");
        }
        if n < 16 {
            assert_eq!(before.reads, after.reads);
            assert_eq!(before.sectors, after.sectors);
            assert_eq!(after.pairs, 0);
        }
    }
}

#[test]
fn compressed_tracks_keep_the_same_reads_as_single_commands() {
    for pair in [[Flac; 2], [Mp3, Flac]] {
        for cluster in [16, 32, 64] {
            let replay = |chain| run(image(pair, cluster, 64, false), pair, true, chain);
            let single = replay(false);
            let queued = replay(true);
            println!("{pair:?} cluster {cluster} {single:?} -> {queued:?}");
            assert!(single.sectors > single.reads, "exercise multi-sector reads");
            assert_eq!(single, queued);
        }
    }
}
