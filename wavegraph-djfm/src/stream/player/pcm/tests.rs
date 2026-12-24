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
// the mono mix, which would hide an accidental left/right swap.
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
            )
            .await
            .expect("read");
            let Outcome::Frame(n) = result else {
                return (frames, result);
            };
            assert!((1..=FRAME).contains(&n));
            assert_eq!(
                track.as_ref().expect("PCM").rate48,
                data.starts_with(b"FORM")
            );
            frames.extend((0..n).map(|i| [pcm[0][i], pcm[1][i]]));
        }
    })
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
fn short_extents_and_unsupported_formats_fail_before_any_samples() {
    let mut truncated = wave(16, &[0; 4]);
    truncated.truncate(truncated.len() - 13);
    for data in [truncated, wave(16, &[0; 3]), aiff(24, None, &[0; 5])] {
        assert!(matches!(read(&data), (frames, Outcome::Failed) if frames.is_empty()));
    }
    let mut high_rate = wave(16, &[0; 4]);
    high_rate[24..28].copy_from_slice(&96000_u32.to_le_bytes());
    assert!(matches!(
        read(&high_rate).1,
        Outcome::Unsupported(Format::PcmRate)
    ));
    assert!(matches!(
        read(&aiff(16, Some(b"ulaw"), &[0; 4])).1,
        Outcome::Unsupported(Format::Encoding)
    ));
}
