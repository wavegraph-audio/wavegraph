// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Read one fixed audio sample description. AAC, FLAC, and Apple
//! Lossless carry decoder setup bytes. MP3 and QuickTime PCM use
//! fields in the sound sample description itself.

use super::{AudioSpec, Codec, LIMIT, MALFORMED, PcmFormat, Result, Source, Span, Vec};
use crate::container::copy_bytes;

pub(super) fn description(
    source: &mut dyn Source,
    table: Span,
) -> Result<Option<(Codec, Vec<u8>)>> {
    let mut entries = table.child(source, b"stsd")?;
    entries.take(4)?;
    if entries.word(source)? != 1 {
        return Ok(None);
    }
    let (kind, mut entry) = entries.next(source)?.ok_or(MALFORMED)?;
    if !matches!(
        &kind,
        b"mp4a"
            | b"alac"
            | b"fLaC"
            | b".mp3"
            | b"lpcm"
            | b"sowt"
            | b"twos"
            | b"raw "
            | b"in24"
            | b"in32"
            | b"fl32"
            | b"fl64"
    ) {
        return Ok(None);
    }

    // The first 28 bytes contain SampleEntry, version, revision, vendor,
    // channel count, nominal bit depth, compression ID, packet size, and
    // a 16.16 fixed-point rate. Version 1 specifies the actual byte width
    // in its extension. Version 2 supersedes these fields for LPCM.
    entry.take(8)?;
    let version = u16::from_be_bytes(entry.read(source)?);
    entry.take(6)?;
    let channels = usize::from(u16::from_be_bytes(entry.read(source)?));
    let nominal = u32::from(u16::from_be_bytes(entry.read(source)?));
    entry.take(4)?;
    let rate = entry.word(source)? >> 16;
    let spec = AudioSpec { channels, rate };
    let bits = match version {
        0 => nominal,
        1 => {
            entry.take(4)?;
            let bytes = entry.word(source)?;
            entry.take(8)?;
            bytes.checked_mul(8).ok_or(LIMIT)?
        }
        2 if &kind == b"lpcm" => return lpcm(source, entry),
        2 => {
            entry.take(36)?;
            nominal
        }
        _ => return Ok(None),
    };

    let config = match &kind {
        b".mp3" => return Ok(Some((Codec::Mp3(spec), Vec::new()))),
        b"mp4a" => b"esds",
        b"alac" => b"alac",
        b"fLaC" => b"dfLa",
        _ => {
            let mut big = false;
            if let Some(wave) = entry.find(source, b"wave")?
                && let Some(mut endian) = wave.find(source, b"enda")?
            {
                big = u16::from_be_bytes(endian.read(source)?) == 0;
            }
            let format = match (&kind, bits, big) {
                (b"raw ", 8, _) => PcmFormat::U8,
                (b"sowt", 16, _) => PcmFormat::S16Le,
                (b"twos", 16, _) => PcmFormat::S16Be,
                (b"in24", 24, false) => PcmFormat::S24Le,
                (b"in24", 24, true) => PcmFormat::S24Be,
                (b"in32", 32, false) => PcmFormat::S32Le,
                (b"in32", 32, true) => PcmFormat::S32Be,
                (b"fl32", 32, false) => PcmFormat::F32Le,
                (b"fl32", 32, true) => PcmFormat::F32Be,
                (b"fl64", 64, false) => PcmFormat::F64Le,
                (b"fl64", 64, true) => PcmFormat::F64Be,
                _ => return Ok(None),
            };
            return Ok(Some((Codec::Pcm(spec, format), Vec::new())));
        }
    };
    let mut payload = if let Some(body) = entry.find(source, config)? {
        body
    } else if let Some(wave) = entry.find(source, b"wave")? {
        wave.child(source, config)?
    } else {
        return Ok(None);
    };
    let flags = payload.word(source)?;
    match config {
        b"dfLa" => {
            // The metadata block header is a last-block bit, a seven-bit
            // type, and a 24-bit length. STREAMINFO is type 0, 34 bytes.
            if flags != 0 || payload.word(source)? & 0x7fff_ffff != 34 {
                return Err(MALFORMED);
            }
            Ok(Some((
                Codec::Flac,
                copy_bytes(&payload.read::<34>(source)?)?,
            )))
        }
        b"alac" => Ok(Some((Codec::Alac, payload.load(source, 64 * 1024)?))),
        _ => {
            let data = payload.load(source, 64 * 1024)?;
            audio_config(&data, spec)
                .map(|(codec, config)| Ok((codec, copy_bytes(config)?)))
                .transpose()
        }
    }
}

// Apple QuickTime File Format, Sound Sample Description Version 2.
// The rate is stored as an IEEE binary64, the layout as Core Audio flags.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "The finite, positive rate is range-checked and must round-trip exactly."
)]
fn lpcm(source: &mut dyn Source, mut entry: Span) -> Result<Option<(Codec, Vec<u8>)>> {
    entry.take(4)?;
    let rate = f64::from_be_bytes(entry.read(source)?);
    if !(1.0..=f64::from(u32::MAX)).contains(&rate) || f64::from(rate as u32) != rate {
        return Err(MALFORMED);
    }
    let channels = usize::try_from(entry.word(source)?).map_err(|_| LIMIT)?;
    if entry.word(source)? != 0x7f00_0000 {
        return Err(MALFORMED);
    }
    let bits = entry.word(source)?;
    let flags = entry.word(source)?;
    let bytes = entry.word(source)?;
    let frames = entry.word(source)?;
    if flags & 0x20 != 0 {
        return Ok(None); // Non-interleaved audio.
    }
    // Flag bits 0, 1, and 2 mean floating point, big-endian, and
    // signed integer respectively. Packed 8-bit samples have no endian.
    let format = match (bits, flags & 7) {
        (8, 0 | 2) => PcmFormat::U8,
        (8, 4 | 6) => PcmFormat::S8,
        (16, 0) => PcmFormat::U16Le,
        (16, 2) => PcmFormat::U16Be,
        (16, 4) => PcmFormat::S16Le,
        (16, 6) => PcmFormat::S16Be,
        (24, 0) => PcmFormat::U24Le,
        (24, 2) => PcmFormat::U24Be,
        (24, 4) => PcmFormat::S24Le,
        (24, 6) => PcmFormat::S24Be,
        (32, 0) => PcmFormat::U32Le,
        (32, 2) => PcmFormat::U32Be,
        (32, 4) => PcmFormat::S32Le,
        (32, 6) => PcmFormat::S32Be,
        (32, 1) => PcmFormat::F32Le,
        (32, 3) => PcmFormat::F32Be,
        (64, 1) => PcmFormat::F64Le,
        (64, 3) => PcmFormat::F64Be,
        _ => return Ok(None),
    };
    // Every nonempty packet must occupy exactly frames times channels
    // times the selected format's encoded width, with no plane padding.
    let expected = usize::try_from(frames)
        .ok()
        .and_then(|n| n.checked_mul(channels))
        .and_then(|n| n.checked_mul(format.layout().0))
        .ok_or(LIMIT)?;
    if expected == 0 || expected != usize::try_from(bytes).map_err(|_| LIMIT)? {
        return Err(MALFORMED);
    }
    let spec = AudioSpec {
        channels,
        rate: rate as u32,
    };
    Ok(Some((Codec::Pcm(spec, format), Vec::new())))
}

// ISO/IEC 14496-1 section 8.3. Each descriptor has a type tag and
// one to four base-128 length digits. Bound the next descriptor by the
// payload of its parent, never by the remaining bytes in the file.
pub(super) fn descriptor(data: &[u8], tag: u8) -> Option<&[u8]> {
    let (&kind, mut rest) = data.split_first()?;
    if kind != tag {
        return None;
    }
    let mut size = 0_u32;
    for _ in 0..4 {
        let (&digit, tail) = rest.split_first()?;
        rest = tail;
        size = (size << 7) | u32::from(digit & 127);
        if digit & 128 == 0 {
            return rest.get(..usize::try_from(size).ok()?);
        }
    }
    None
}

fn audio_config(data: &[u8], spec: AudioSpec) -> Option<(Codec, &[u8])> {
    // The ES descriptor has a two-byte ID, flags, and optionally a
    // dependency ID, length-prefixed URL, and OCR stream ID.
    let es = descriptor(data, 3)?;
    let flags = *es.get(2)?;
    let mut rest = es.get(3..)?;
    if flags & 0x80 != 0 {
        rest = rest.get(2..)?;
    }
    if flags & 0x40 != 0 {
        let (&len, url) = rest.split_first()?;
        rest = url.get(usize::from(len)..)?;
    }
    if flags & 0x20 != 0 {
        rest = rest.get(2..)?;
    }

    // An audio DecoderConfigDescriptor has a 13-byte prefix. The
    // DecoderSpecificInfo that follows is the AAC AudioSpecificConfig.
    let config = descriptor(rest, 4)?;
    if *config.get(1)? >> 2 != 5 {
        return None;
    }
    match *config.first()? {
        0x40 | 0x67 => Some((Codec::Aac, descriptor(config.get(13..)?, 5)?)),
        // MPEG-2 and MPEG-1 Layer III have no AudioSpecificConfig.
        0x69 | 0x6b => Some((Codec::Mp3(spec), &[])),
        _ => None,
    }
}
