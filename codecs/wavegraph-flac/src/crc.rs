// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! FLAC protects the header separately from the frame. Both checksums
//! process the most significant bit first, without reflection or a final XOR.

/// Header CRC-8 using x^8 + x^2 + x + 1 (RFC 9639, Section 9.1.8).
pub(crate) fn header_crc(bytes: &[u8]) -> u8 {
    // The leading term cancels when reducing the outgoing bit, leaving
    // 0x07. The short header needs no lookup table.
    let mut crc = 0u8;
    for &b in bytes {
        crc ^= b;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x80 != 0 { 0x07 } else { 0 };
        }
    }
    crc
}

/// Incremental frame CRC-16 using x^16 + x^15 + x^2 + 1 (RFC 9639, Section 9.3).
///
/// Start with zero. Including the two big-endian checksum bytes in a
/// complete frame produces a zero remainder.
#[derive(Debug, Default, Clone, Copy)]
pub struct Crc16Ansi {
    state: u16,
}

impl Crc16Ansi {
    /// Continue from a previous remainder, or start with zero.
    #[must_use]
    pub const fn new(state: u16) -> Self {
        Self { state }
    }

    /// Current remainder, without changing the running state.
    #[must_use]
    pub const fn crc(&self) -> u16 {
        self.state
    }

    /// Include the next consecutive bytes of the frame.
    pub fn process_buf_bytes(&mut self, buf: &[u8]) {
        // CRC is linear over XOR. Split a group into eight independent
        // byte contributions. The incoming state occupies the top 16 bits
        // of this group, so mix it into the first two bytes before lookup.
        let (groups, tail) = buf.as_chunks::<8>();
        for bytes in groups {
            let [hi, lo] = self.state.to_be_bytes();
            self.state = TABLE[7][usize::from(hi ^ bytes[0])]
                ^ TABLE[6][usize::from(lo ^ bytes[1])]
                ^ TABLE[5][usize::from(bytes[2])]
                ^ TABLE[4][usize::from(bytes[3])]
                ^ TABLE[3][usize::from(bytes[4])]
                ^ TABLE[2][usize::from(bytes[5])]
                ^ TABLE[1][usize::from(bytes[6])]
                ^ TABLE[0][usize::from(bytes[7])];
        }

        // The tail advances one byte at a time. The low byte becomes
        // the high byte and the table reduces the previous high byte.
        for &byte in tail {
            let hi = self.state.to_be_bytes()[0];
            self.state = (self.state << 8) ^ TABLE[0][usize::from(hi ^ byte)];
        }
    }
}

// TABLE[n][b] is the remainder of byte b followed by n zero bytes.
// Reducing x^16 leaves x^15 + x^2 + 1, represented by 0x8005.
// Advance each column eight bits per row, entirely at compile time.
static TABLE: [[u16; 256]; 8] = {
    let mut table = [[0; 256]; 8];
    let mut b = 0u16;
    while b < 256 {
        let mut rem = b << 8;
        let mut row = 0;
        while row < 8 {
            let mut i = 0;
            while i < 8 {
                rem = (rem << 1) ^ if rem & 0x8000 != 0 { 0x8005 } else { 0 };
                i += 1;
            }
            table[row][b as usize] = rem;
            row += 1;
        }
        b += 1;
    }
    table
};

#[test]
fn crc_check_values_and_split_updates() {
    let bytes = b"123456789";
    assert_eq!(header_crc(bytes), 0xf4);
    for split in 0..=bytes.len() {
        let mut crc = Crc16Ansi::new(0);
        crc.process_buf_bytes(&bytes[..split]);
        crc.process_buf_bytes(&bytes[split..]);
        assert_eq!(crc.crc(), 0xfee8);
    }
}
