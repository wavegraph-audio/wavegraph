// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use core::ops::RangeInclusive;

/// Encoding and byte order of each interleaved sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcmFormat {
    /// Signed 8-bit.
    S8,
    /// Unsigned 8-bit.
    U8,
    /// Signed 16-bit, little-endian.
    S16Le,
    /// Signed 16-bit, big-endian.
    S16Be,
    /// Unsigned 16-bit, little-endian.
    U16Le,
    /// Unsigned 16-bit, big-endian.
    U16Be,
    /// Signed packed 24-bit, little-endian.
    S24Le,
    /// Signed packed 24-bit, big-endian.
    S24Be,
    /// Unsigned packed 24-bit, little-endian.
    U24Le,
    /// Unsigned packed 24-bit, big-endian.
    U24Be,
    /// Signed 32-bit, little-endian.
    S32Le,
    /// Signed 32-bit, big-endian.
    S32Be,
    /// Unsigned 32-bit, little-endian.
    U32Le,
    /// Unsigned 32-bit, big-endian.
    U32Be,
    /// IEEE binary32, little-endian.
    F32Le,
    /// IEEE binary32, big-endian.
    F32Be,
    /// IEEE binary64, little-endian.
    F64Le,
    /// IEEE binary64, big-endian.
    F64Be,
    /// ITU-T G.711 A-law.
    ALaw,
    /// ITU-T G.711 mu-law.
    MuLaw,
}

impl PcmFormat {
    /// Encoded bytes per sample and valid precision in bits. G.711 uses
    /// one encoded byte to represent a 16-bit linear sample.
    /// WAV and AIFF place valid integer bits at the most significant end
    /// of the container. Precision affects validation, never packet stride.
    #[inline]
    #[must_use]
    pub const fn layout(self) -> (usize, RangeInclusive<u32>) {
        use PcmFormat::*;
        match self {
            S8 | U8 => (1, 1..=8),
            S16Le | S16Be | U16Le | U16Be => (2, 1..=16),
            S24Le | S24Be | U24Le | U24Be => (3, 1..=24),
            S32Le | S32Be | U32Le | U32Be => (4, 1..=32),
            F32Le | F32Be => (4, 32..=32),
            F64Le | F64Be => (8, 64..=64),
            ALaw | MuLaw => (1, 16..=16),
        }
    }
}
