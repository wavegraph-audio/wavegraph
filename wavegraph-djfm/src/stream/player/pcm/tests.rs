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
