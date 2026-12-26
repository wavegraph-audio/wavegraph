// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::{BitReader, Error, Result};

// Seven bits cover common MPEG and AAC codewords with 256 bytes per codebook.
const PREFIX_BITS: u32 = 7;
const PREFIX_SIZE: usize = 1 << PREFIX_BITS;

// Store the number of bits consumed (0..=7) below the signed tree edge.
// Zero bits and edge zero mean "start at the root".
const LEN_BITS: u32 = PREFIX_BITS.ilog2() + 1;
const LEN_MASK: i16 = (1 << LEN_BITS) - 1;
type Prefix = [i16; PREFIX_SIZE];

/// A complete, MSB-first Huffman prefix tree suitable for static storage.
/// A tree with N internal nodes encodes N + 1 symbols in four bytes per internal node
/// plus a fixed lookup table for the first seven bits.
#[derive(Debug)]
pub struct HuffmanTree<const N: usize> {
    nodes: [[i16; 2]; N],
    prefix: Prefix,
}

impl<const N: usize> HuffmanTree<N> {
    /// Build a tree from right-aligned codewords, bit lengths, and symbol values.
    ///
    /// # Panics
    ///
    /// Panics for invalid or incomplete prefix codes, lengths outside 1..=32, or node indices
    /// or symbols exceeding i16::MAX. Use this constructor in a constant for fixed codebooks.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_wrap,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The assertions bound symbols and node indices to 15 bits and depths to 32 bits."
    )]
    pub const fn new(codes: &[u32], lengths: &[u8], values: &[u16]) -> Self {
        assert!(N > 0 && N <= i16::MAX as usize);
        assert!(
            codes.len() == N + 1 && lengths.len() == codes.len() && values.len() == codes.len()
        );
        // Each bit selects a child. Positive indices name internal nodes,
        // zero marks an unused edge, and a complemented symbol is negative.
        let mut nodes = [[0; 2]; N];
        let mut next = 1;
        let mut symbol = 0;
        while symbol < codes.len() {
            let mut node = 0;
            let mut shift = lengths[symbol];
            assert!(shift > 0 && shift <= 32 && (shift == 32 || codes[symbol] >> shift == 0));
            assert!(values[symbol] <= i16::MAX as u16);
            loop {
                shift -= 1;
                let bit = ((codes[symbol] >> shift) & 1) as usize;
                let edge = nodes[node][bit];
                if shift == 0 {
                    assert!(edge == 0);
                    nodes[node][bit] = !(values[symbol] as i16);
                    break;
                }
                assert!(edge >= 0);
                if edge == 0 {
                    assert!(next < N);
                    nodes[node][bit] = next as i16;
                    next += 1;
                }
                node = nodes[node][bit] as usize;
            }
            symbol += 1;
        }
        assert!(next == N);

        // Walk all seven-bit prefixes once at compile time. Short codes stop
        // at a leaf before consuming any bits from the following symbol.
        let mut prefix = [0; PREFIX_SIZE];
        let mut index = 0;
        while index < PREFIX_SIZE {
            let mut edge = 0i16;
            let mut length = 0;
            while length < PREFIX_BITS as u8 && edge >= 0 {
                length += 1;
                let bit = (index >> (PREFIX_BITS as u8 - length)) & 1;
                edge = nodes[edge as usize][bit];
            }
            // An arithmetic shift recovers a complemented leaf or a node
            // index if it fits in the remaining 13 bits. For larger public
            // codebooks leave the entry at zero and use the full tree.
            let packed = (edge << LEN_BITS) | length as i16;
            if packed >> LEN_BITS == edge {
                prefix[index] = packed;
            }
            index += 1;
        }
        Self { nodes, prefix }
    }

    /// Borrow this tree for use alongside codebooks of other sizes.
    #[must_use]
    pub const fn as_codebook(&self) -> HuffmanCodebook<'_> {
        HuffmanCodebook {
            nodes: &self.nodes,
            prefix: Some(&self.prefix),
        }
    }
}

/// A borrowed view of a fixed Huffman tree.
#[derive(Clone, Copy, Debug)]
pub struct HuffmanCodebook<'a> {
    nodes: &'a [[i16; 2]],
    prefix: Option<&'a Prefix>,
}

impl HuffmanCodebook<'_> {
    /// Empty codebook for a table selector with no symbols.
    pub const EMPTY: Self = Self {
        nodes: &[],
        prefix: None,
    };

    /// Whether this codebook has no symbols.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.prefix.is_none()
    }

    /// Read one symbol and return its value and codeword length.
    ///
    /// # Errors
    ///
    /// Returns an error on an empty table or a truncated codeword.
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_sign_loss,
        reason = "Only nonnegative node indices and complemented leaf values are converted. Each code is at most 32 bits."
    )]
    #[inline]
    pub fn read(&self, bits: &mut BitReader<'_>) -> Result<(u16, u32)> {
        let Some(prefix) = self.prefix else {
            return Err(Error::DecodeError("empty Huffman codebook"));
        };
        bits.prefetch_buffered_bits(u32::BITS)?;
        // A codeword is at most 32 bits. Look up its prefix and resolve any suffix in a local
        // copy of the cache. A symbol is valid only if all of its bits were actually available.
        let mut word = (bits.get_bits() >> u32::BITS) as u32;
        let index = (word >> (u32::BITS - PREFIX_BITS)) as usize;
        let entry = prefix[index];
        let mut len = (entry & LEN_MASK) as u32;
        let mut edge = entry >> LEN_BITS;
        word <<= len;
        while edge >= 0 {
            edge = self.nodes[edge as usize][(word >> (u32::BITS - 1)) as usize];
            word <<= 1;
            len += 1;
        }
        if len > bits.num_bits_left() {
            // Prefetch exhausted the packet before reaching 32 bits.
            // The walk reached a leaf only after reading zero padding,
            // so the entire real prefix belongs to this truncated code.
            bits.consume_bits(bits.num_bits_left())?;
            return Err(Error::UnexpectedEof);
        }
        bits.consume_bits(len)?;
        Ok((!edge as u16, len))
    }
}

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "Synthetic codes use lengths 1 through 32 and alignments 0 through 7."
)]
mod tests {
    use super::*;

    // The nonzero codes are 1, 01, 001, ... through the maximum supported length.
    const TREE: HuffmanTree<32> = {
        let mut codes = [1; 33];
        let mut lengths = [32; 33];
        let mut values = [0x7fff; 33];
        let mut i = 0;
        while i < 32 {
            lengths[i] = i as u8 + 1;
            values[i] = i as u16;
            i += 1;
        }
        codes[32] = 0;
        HuffmanTree::new(&codes, &lengths, &values)
    };

    #[test]
    fn wide_leaves_keep_the_full_symbol_and_consume_only_their_code() {
        const WIDE: HuffmanTree<2> = HuffmanTree::new(&[0, 2, 3], &[1, 2, 2], &[4095, 4096, 32767]);
        let book = WIDE.as_codebook();
        // The last compact leaf, the first wide leaf, the largest
        // public symbol, then three bits from the next field.
        let mut bits = BitReader::new(&[0b0101_1101]);
        assert_eq!(book.read(&mut bits).expect("0"), (4095, 1));
        assert_eq!(book.read(&mut bits).expect("10"), (4096, 2));
        assert_eq!(book.read(&mut bits).expect("11"), (32767, 2));
        assert_eq!(bits.read_bits_leq32(3).expect("sentinel"), 5);
    }

    #[test]
    fn reads_all_lengths_on_both_sides_of_byte_boundaries() {
        for len in 1..=32 {
            for leading in 0..8 {
                let mut bytes = [0u8; 6];
                let last_bit = leading + len - 1;
                bytes[(last_bit / 8) as usize] = 1 << (7 - last_bit % 8);
                let sentinel = last_bit + 1;
                bytes[(sentinel / 8) as usize] |= 1 << (7 - sentinel % 8);

                let mut slice = BitReader::new(&bytes);
                slice.ignore_bits(leading).expect("valid test code");
                let expected = (len as u16 - 1, len);
                assert_eq!(
                    TREE.as_codebook()
                        .read(&mut slice)
                        .expect("valid test code"),
                    expected
                );
                assert_eq!(slice.read_bit().expect("valid test code"), 1);
            }
        }
    }

    #[test]
    fn rejects_truncated_codes_and_accepts_codes_ending_at_eof() {
        let bytes = [0u8; 4];
        for missing in 0..=32 {
            let mut slice = BitReader::new(&bytes);
            slice.ignore_bits(missing).expect("valid test code");
            let from_slice = TREE.as_codebook().read(&mut slice);
            if missing == 0 {
                assert_eq!(from_slice.expect("valid test code"), (0x7fff, 32));
            } else {
                assert!(from_slice.is_err());
            }
            assert!(slice.read_bit().is_err());
        }

        let mut slice = BitReader::new(&[1, 0xa5]);
        slice.ignore_bits(7).expect("seven padding bits");
        assert!(HuffmanCodebook::EMPTY.read(&mut slice).is_err());
        assert_eq!(
            TREE.as_codebook().read(&mut slice).expect("one bit"),
            (0, 1)
        );
        assert_eq!(slice.read_bits_leq32(8).expect("sentinel"), 0xa5);
    }

    #[test]
    fn reads_across_a_drained_word() {
        let mut bytes = [0; 12];
        bytes[11] = 0b0000_0101;
        let mut slice = BitReader::new(&bytes);
        slice.ignore_bits(61).expect("valid test code");
        assert_eq!(
            TREE.as_codebook()
                .read(&mut slice)
                .expect("valid test code"),
            (0x7fff, 32)
        );
        assert_eq!(slice.read_bits_leq32(3).expect("valid test code"), 5);
        assert!(TREE.as_codebook().read(&mut slice).is_err());
    }
}
