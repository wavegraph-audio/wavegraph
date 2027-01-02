// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! QuickTime item-list tags. Read the text fields used by the library,
//! including iTunes free-form keys. Skip picture bodies during scans.

use super::{Result, Source, Span, Tags};
use crate::container::{ALLOCATION, text_buffer};
use alloc::string::String;
use core::fmt::{self, Write};

const MAX_TEXT: u64 = 64 * 1024;
const MAX_ART: u64 = 16 * 1024 * 1024;

pub(super) fn read(source: &mut dyn Source, parent: Span, tags: &mut dyn Tags) -> Result<()> {
    let user = parent.find(source, b"udta")?;
    for scope in [Some(parent), user].into_iter().flatten() {
        let Some(mut meta) = scope.find(source, b"meta")? else {
            continue;
        };
        // ISO meta is a FullBox. Older QuickTime writers omitted its
        // version and flags and started immediately with the handler.
        let mut first = meta;
        if first.word(source)? == 0 {
            meta = first;
        }
        let Some(mut items) = meta.find(source, b"ilst")? else {
            continue;
        };
        while let Some((name, mut item)) = items.next(source)? {
            let custom;
            let key = match &name {
                b"\xa9nam" => "TITLE",
                b"\xa9ART" => "ARTIST",
                b"\xa9alb" => "ALBUM",
                b"tmpo" => "BPM",
                b"covr" if tags.wants_picture() => "covr",
                b"----" => {
                    let Some(mut field) = item.find(source, b"name")? else {
                        continue;
                    };
                    field.take(4)?;
                    if field.len() > MAX_TEXT {
                        continue;
                    }
                    custom = field.load(source, MAX_TEXT)?;
                    let Ok(key) = core::str::from_utf8(&custom) else {
                        continue;
                    };
                    key
                }
                _ => continue,
            };
            while let Some((kind, mut value)) = item.next(source)? {
                if &kind != b"data" || value.len() < 8 {
                    continue;
                }
                let format = value.word(source)?;
                value.take(4)?; // Locale.
                if &name == b"covr" {
                    if !tags.wants_picture() || value.len() > MAX_ART {
                        continue;
                    }
                    let image = value.load(source, MAX_ART)?;
                    let mime = match (format, image.as_slice()) {
                        (13, _) | (_, [0xff, 0xd8, ..]) => "image/jpeg",
                        (14, _) | (_, [0x89, b'P', b'N', b'G', ..]) => "image/png",
                        (12, _) | (_, [b'G', b'I', b'F', ..]) => "image/gif",
                        (27, _) | (_, [b'B', b'M', ..]) => "image/bmp",
                        _ => continue,
                    };
                    tags.picture(0, mime, &image);
                } else if value.len() <= MAX_TEXT {
                    let data = value.load(source, MAX_TEXT)?;
                    text(tags, key, format, &data)?;
                }
            }
        }
    }
    Ok(())
}

// A binary tempo can render to many more decimal digits than its
// encoded width. Reserve for the formatter's actual output as it arrives.
fn number(tags: &mut dyn Tags, key: &str, n: impl fmt::Display) -> Result<()> {
    struct Decimal(String);
    impl Write for Decimal {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0.try_reserve(s.len()).map_err(|_| fmt::Error)?;
            self.0.push_str(s);
            Ok(())
        }
    }
    let mut value = Decimal(String::new());
    write!(value, "{n}").map_err(|_| ALLOCATION)?;
    tags.text(key, &value.0);
    Ok(())
}

fn text(tags: &mut dyn Tags, key: &str, format: u32, data: &[u8]) -> Result<()> {
    // QuickTime File Format, Metadata Item Atoms, data type codes.
    // A binary tempo can use signed, unsigned, or floating-point storage.
    match format {
        1 => {
            if let Ok(value) = core::str::from_utf8(data) {
                tags.text(key, value);
            }
        }
        2 if data.len().is_multiple_of(2) => {
            let units = data
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_be_bytes);
            let mut value = text_buffer(units.len())?;
            for ch in char::decode_utf16(units) {
                let Ok(ch) = ch else { return Ok(()) };
                value.push(ch);
            }
            tags.text(key, value.trim_start_matches('\u{feff}'));
        }
        21 | 22 if (1..=8).contains(&data.len()) => {
            let negative = format == 21 && data[0] & 0x80 != 0;
            let n = data
                .iter()
                .fold(0_u64, |n, &byte| (n << 8) | u64::from(byte));
            if !negative {
                number(tags, key, n)?;
            }
        }
        23 => {
            if let Ok(bytes) = data.try_into() {
                number(tags, key, f32::from_be_bytes(bytes))?;
            }
        }
        24 => {
            if let Ok(bytes) = data.try_into() {
                number(tags, key, f64::from_be_bytes(bytes))?;
            }
        }
        _ => (),
    }
    Ok(())
}
