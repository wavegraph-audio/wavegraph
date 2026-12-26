// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Compare decoded ALAC samples against the exact encoder input.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "The test signal has 4381 samples within signed 24-bit range."
)]

use wavegraph_alac::AlacFrameDecoder;
use wavegraph_codec::{Error, Result};

// FFmpeg's ALAC encoder, using bitexact mode, encoded the s24le samples defined below at
// 44100 Hz. The fixture has a complete 4096-sample packet and a partial 285-sample packet.
// These independent offsets (ffprobe -show_packets -show_data) isolate codec tests from MP4.
const M4A: &[u8] = include_bytes!("data/stereo.m4a");

fn config() -> &'static [u8] {
    &M4A[16083..16107]
}

fn expected(i: i32) -> [i32; 2] {
    let left = if (i / 193) % 4 == 3 {
        0
    } else {
        (i % 127 - 63) * 24001
    };
    let right = if (i / 149) % 3 == 2 {
        -255
    } else {
        (i % 91 - 45) * 31207
    };
    [left << 8, right << 8]
}

#[test]
fn stereo_24bit_matches_source_including_low_bits_and_zero_runs() -> Result<()> {
    let mut decoder = AlacFrameDecoder::try_new(config())?;
    assert_eq!(decoder.max_frames(), 4096);
    assert_eq!(decoder.spec().rate, 44100);
    assert_eq!(decoder.spec().channels, 2);
    let mut offset = 0;
    let mut pcm = [[-1i32; 4097]; 2];
    for (packet, frames) in [(&M4A[44..14543], 4096), (&M4A[14543..15614], 285)] {
        // The final packet is independent and needs less than max_frames().
        decoder.reset();
        let [left, right] = &mut pcm;
        left.fill(-1);
        right.fill(-1);
        assert!(matches!(
            decoder.decode_into(packet, &mut [left, &mut right[..128]]),
            Err(Error::LimitError(_))
        ));
        assert!(left.iter().chain(right.iter()).all(|&s| s == -1));
        assert_eq!(
            decoder.decode_into(packet, &mut [&mut left[..frames], &mut right[..frames]])?,
            frames
        );
        for i in 0..frames {
            assert_eq!([left[i], right[i]], expected(offset));
            offset += 1;
        }
        assert!(pcm.iter().all(|p| p[frames..].iter().all(|&s| s == -1)));
    }
    Ok(())
}

#[test]
fn uncompressed_mono() -> Result<()> {
    let mut cookie = [0; 24];
    cookie.copy_from_slice(config());
    cookie[0..4].copy_from_slice(&3_u32.to_be_bytes());
    cookie[5] = 16;
    cookie[9] = 1;
    // SCE, full frame, no separate tail bits, uncompressed, three samples, END.
    let data = [0x00, 0x00, 0x03, 0x00, 0x00, 0x24, 0x68, 0xff, 0xff, 0xc0];
    let mut decoder = AlacFrameDecoder::try_new(&cookie)?;
    let mut mono = [42; 3];
    let mut unused = [123; 3];
    assert!(decoder.decode_into(&data[..8], &mut [&mut mono]).is_err());
    assert_eq!(
        decoder.decode_into(&data, &mut [&mut mono, &mut unused])?,
        3
    );
    assert_eq!(mono, [i32::MIN, 0x1234_0000, 0x7fff_0000]);
    assert_eq!(unused, [123; 3]);
    Ok(())
}

#[test]
fn cookie_checks_atom_lengths_and_channel_layout() -> Result<()> {
    let mut cookie = [0; 72];
    cookie[4..8].copy_from_slice(b"frma");
    cookie[16..20].copy_from_slice(b"alac");
    cookie[24..48].copy_from_slice(config());
    cookie[48..60].copy_from_slice(b"\0\0\0\x18chan\0\0\0\0");
    cookie[60..64].copy_from_slice(&0x65_0002_u32.to_be_bytes());
    for end in 0..48 {
        assert!(AlacFrameDecoder::try_new(&cookie[..end]).is_err());
    }
    assert_eq!(AlacFrameDecoder::try_new(&cookie)?.spec().channels, 2);
    cookie[63] = 1;
    assert!(AlacFrameDecoder::try_new(&cookie).is_err());
    Ok(())
}
