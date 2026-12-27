// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! End-to-end checks against two synthetic streams encoded by FFmpeg.
//! Supplying the byte ranges here keeps the tests independent of a demuxer.

use wavegraph_codec::{Error, Result};
use wavegraph_flac::{Crc16Ansi, FlacFrameDecoder, FlacStreamInfo};

const FILE: &[u8] = include_bytes!("data/mid-side.flac");
const WIDE: &[u8] = include_bytes!("data/mid-side-32.flac");

#[test]
fn all_samples_including_the_short_final_block() -> Result<()> {
    // FFmpeg used mid/side stereo at 44.1 kHz with 192 samples per full block.
    // In the 32-bit stream L - R exceeds i32 on every sample.
    for (file, depth, offsets) in [
        (FILE, 24, [60, 763, 1473, 1911]),
        (WIDE, 32, [60, 732, 1413, 1857]),
    ] {
        let info = FlacStreamInfo::parse(&file[8..42])?;
        assert_eq!(info.bits_per_sample, depth);
        assert_eq!(info.n_samples, Some(487));
        assert_eq!((info.block_len_min, info.block_len_max), (192, 192));
        assert_eq!(
            info.md5.as_ref().map(<[_; 16]>::as_slice),
            Some(&file[26..42])
        );
        let mut decoder = FlacFrameDecoder::try_new(&info)?;
        assert_eq!(decoder.spec().rate, 44_100);
        assert_eq!(decoder.spec().channels, 2);

        let mut index = 0i32;
        for (bounds, frames) in offsets.windows(2).zip([192, 192, 103]) {
            let frame = &file[bounds[0]..bounds[1]];
            let mut left = [123; 193];
            let mut right = [123; 193];
            assert_eq!(
                decoder.decode_into(frame, &mut [&mut left, &mut right])?,
                frames
            );
            for i in 0..frames {
                // Recreate each source sample from its absolute position.
                let [l, r] = if depth == 24 {
                    let l = (index * 174_763) % 12_000_001 - 6_000_000;
                    let r = l + (index * 19) % 513 - 256;
                    [l << 8, r << 8]
                } else {
                    let l = index * 97_117 + 1_151_111_111;
                    [l, -l + index % 5 - 2]
                };
                assert_eq!([left[i], right[i]], [l, r]);
                index += 1;
            }
            assert_eq!([left[frames], right[frames]], [123; 2]);
        }
        assert_eq!(index, 487);
    }
    Ok(())
}

#[test]
fn short_planes_are_untouched_and_retryable() -> Result<()> {
    let info = FlacStreamInfo::parse(&FILE[8..42])?;
    let mut decoder = FlacFrameDecoder::try_new(&info)?;
    let frame = &FILE[60..763];
    let mut left = [123; 192];
    let mut right = [123; 192];
    assert!(matches!(
        decoder.decode_into(frame, &mut [&mut left, &mut right[..191]]),
        Err(Error::LimitError(_))
    ));
    assert_eq!(left, [123; 192]);
    assert_eq!(right, [123; 192]);
    assert!(matches!(
        decoder.decode_into(frame, &mut [&mut left]),
        Err(Error::LimitError(_))
    ));
    assert_eq!(
        decoder.decode_into(frame, &mut [&mut left, &mut right])?,
        192
    );

    // A seek can jump straight to the last frame with only 103 samples of space.
    decoder.reset();
    assert_eq!(
        decoder.decode_into(&FILE[1473..], &mut [&mut left[..103], &mut right[..103]])?,
        103
    );
    Ok(())
}

#[test]
fn checks_both_crcs_and_rejects_truncated_or_concatenated_frames() -> Result<()> {
    let info = FlacStreamInfo::parse(&FILE[8..42])?;
    let mut decoder = FlacFrameDecoder::try_new(&info)?;
    let mut out = [&mut [0; 192][..], &mut [0; 192][..]];
    let mut frame = [0; 703];
    frame.copy_from_slice(&FILE[60..763]);
    assert!(decoder.decode_into(&frame[..702], &mut out).is_err());
    // Both frames have a zero CRC remainder, so their concatenation also does.
    assert!(decoder.decode_into(&FILE[60..1473], &mut out).is_err());
    frame[12] ^= 1;
    assert!(matches!(
        decoder.decode_into(&frame, &mut out),
        Err(Error::DecodeError(_))
    ));

    // Restore the payload, change the header CRC only, and recompute the frame CRC.
    frame[12] ^= 1;
    frame[5] ^= 1;
    let mut crc = Crc16Ansi::new(0);
    crc.process_buf_bytes(&frame[..701]);
    frame[701..].copy_from_slice(&crc.crc().to_be_bytes());
    assert_eq!(
        decoder.decode_into(&frame, &mut out),
        Err(Error::DecodeError("flac: invalid header checksum"))
    );
    Ok(())
}

#[test]
fn streaminfo_bounds_and_optional_fields() -> Result<()> {
    assert_eq!(size_of::<FlacFrameDecoder>(), 8);
    for bad in [&FILE[8..41], &FILE[8..43], &[0; 34][..]] {
        assert!(FlacStreamInfo::parse(bad).is_err());
    }
    let mut data = [0; 34];
    data[..14].copy_from_slice(&FILE[8..22]);
    data[4..10].fill(0);
    let info = FlacStreamInfo::parse(&data)?;
    assert_eq!(info.n_samples, None);
    assert_eq!(info.md5, None);
    assert_eq!(info.frame_byte_len_max, 0);

    let mut wrong = info;
    wrong.channels = 9;
    assert!(FlacFrameDecoder::try_new(&wrong).is_err());
    // Narrowing first would incorrectly turn both fields into valid values.
    wrong.channels = 258;
    assert!(FlacFrameDecoder::try_new(&wrong).is_err());
    wrong.channels = 2;
    wrong.bits_per_sample = 280;
    assert!(FlacFrameDecoder::try_new(&wrong).is_err());
    wrong = info;
    wrong.channels = 1;
    let mut decoder = FlacFrameDecoder::try_new(&wrong)?;
    assert!(
        decoder
            .decode_into(&FILE[60..763], &mut [&mut [0; 192]])
            .is_err()
    );
    Ok(())
}
