// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

/// As defined in section 9.2.1 of the Vorbis I specification.
///
/// The `ilog` function returns the position number (1 through n) of the highest set bit in the two’s
/// complement integer value `x`.
#[inline(always)]
pub fn ilog(x: u32) -> u32 {
    32 - x.leading_zeros()
}

/// Scalar and vector lookup operations shared by both codebook representations.
pub(crate) trait Book {
    fn dimensions(&self) -> u16;
    fn scalar(&self, bits: &mut crate::BitReaderRtl<'_>) -> wavegraph_codec::Result<u32>;
    fn vector<'a>(
        &'a self,
        bits: &mut crate::BitReaderRtl<'_>,
        scratch: &'a mut [f32; 32],
    ) -> wavegraph_codec::Result<&'a [f32]>;
}

pub(crate) trait Books {
    type Entry<'a>: Book
    where
        Self: 'a;

    fn len(&self) -> usize;
    fn book(&self, index: usize) -> Self::Entry<'_>;
}
