//! Synthetic source frames exercise the same FAT reader and PCM windows
//! used by the controller. No audio fixtures or writable media are needed.

use super::*;
use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};
use wavegraph_dj_core::Key;

#[test]
fn repeatedly_cue_across_the_ring_boundary_without_moving_the_decoder() {
    let mut q = Queue::new();
    q.first = CAPACITY - 103;
    q.position(70_000);
    for i in 0..4800 {
        q.append(&[i]);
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
        assert_eq!(&out.pcm[..4], &[101, 102, 103, 104]);
        assert_eq!(q.producer(), 74_800);
        assert_eq!(out.frame, q.consumed);
        assert!(q.recall(70_000));
        assert!(!q.recall(69_999));
        assert!(!q.recall(74_800));
        assert_eq!(q.consumed, 70_000);
    }
}

fn ramp() -> Vec<u8> {
    // Stereo 16-bit PCM. Both channels carry the same signed sample
    // index modulo 65536. A one-frame error appears in the first tap.
    let mut data = b"RIFF".to_vec();
    data.extend((36 + 4 * 40_000_u32).to_le_bytes());
    data.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    data.extend(44100_u32.to_le_bytes());
    data.extend((4 * 44100_u32).to_le_bytes());
    data.extend(b"\x04\0\x10\0data");
    data.extend((4 * 40_000_u32).to_le_bytes());
    for i in 0..40_000_u16 {
        data.extend(i.to_le_bytes());
        data.extend(i.to_le_bytes());
    }
    data
}

/// Each packet has zero granule lengths. Alternate two bitrates and
/// change padding so a guessed constant byte offset misses the sync.
fn mp3() -> Vec<u8> {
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
            player.install(i, file, controls.decks[i].cue, false);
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
                assert_eq!(out.pcm[0], target.cast_signed());
                assert_eq!(q.trace.frames, 40_000);
            });
            controls.decks[0].playing = false;
            controls.decks[0].jump(u64::from(target));
            assert!(prime(&mut player, &mut volume, &mut controls, 0).await <= 2);
            access(&pipes[0], |q| q.pull(controls.decks[0], &mut out));
            assert!(!out.active());
            assert_eq!(out.frame, u32::from(target));
        }

        // Record a pad after enough packets to require decoder warmup.
        // Move far enough that only its pinned cursor can recall it in
        // fewer than 30 packets. The neighbor stays exactly in place.
        const MARK: u32 = 125_251;
        controls.decks[1].jump(u64::from(MARK));
        prime(&mut player, &mut volume, &mut controls, 1).await;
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
