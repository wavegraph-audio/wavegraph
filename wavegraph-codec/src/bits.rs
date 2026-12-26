//! MSB-first packet reader for the MPEG and lossless codecs.
//!
//! The next bit is always the top bit of `cache`. Bits below the valid prefix
//! are zero, so a caller can peek through the end of a short packet for a
//! prefix-table lookup. Consuming the result still checks the true length.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Bit counts are bounded by the word width before shifting and narrowing."
)]

use crate::{Error, Result};

/// Reader over a borrowed packet. Cloning it saves the current bit position.
#[derive(Debug, Clone)]
pub struct BitReader<'a> {
    bytes: &'a [u8],
    cache: u64,
    available: u32,
}

impl<'a> BitReader<'a> {
    /// Start at the most significant bit of the first byte.
    #[must_use]
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            cache: 0,
            available: 0,
        }
    }

    /// Total remaining bits, including the buffered prefix.
    #[inline]
    #[must_use]
    pub fn bits_left(&self) -> u64 {
        self.bytes.len() as u64 * 8 + u64::from(self.available)
    }

    /// The left-aligned, zero-padded prefix.
    #[inline]
    #[must_use]
    pub fn get_bits(&self) -> u64 {
        self.cache
    }

    /// Number of valid high bits in the prefix.
    #[inline]
    #[must_use]
    pub fn num_bits_left(&self) -> u32 {
        self.available
    }

    /// Append as many whole bytes as fit when fewer than `min_bits` are buffered.
    /// The last prefix can contain fewer bits than requested.
    ///
    /// # Errors
    /// Returns an error if the reader is empty or the requested width exceeds 64.
    #[inline]
    pub fn prefetch_buffered_bits(&mut self, min_bits: u32) -> Result<()> {
        if min_bits > 64 {
            return Err(Error::LimitError("prefix wider than 64 bits"));
        }
        if self.available < min_bits {
            self.refill();
            if self.available == 0 {
                return Err(Error::UnexpectedEof);
            }
        }
        Ok(())
    }

    #[inline]
    fn refill(&mut self) {
        // A whole word is the common case. With a partial prefix, mask out the
        // last incomplete byte so it remains available for the next refill.
        if let Some(word) = self.bytes.first_chunk::<8>() {
            let n = (64 - self.available) / 8;
            if n == 0 {
                return;
            }
            let mask = u64::MAX << (64 - 8 * n);
            self.cache |= (u64::from_be_bytes(*word) & mask) >> self.available;
            self.available += 8 * n;
            self.bytes = &self.bytes[n as usize..];
        } else {
            while self.available <= 56 {
                let Some((&byte, rest)) = self.bytes.split_first() else {
                    break;
                };
                self.cache |= u64::from(byte) << (56 - self.available);
                self.available += 8;
                self.bytes = rest;
            }
        }
    }

    /// Advance within the cached prefix.
    ///
    /// # Errors
    /// Returns an error for a code longer than the valid prefix.
    #[inline]
    pub fn consume_bits(&mut self, n: u32) -> Result<()> {
        self.available = self.available.checked_sub(n).ok_or(Error::UnexpectedEof)?;
        self.cache = if n == 64 { 0 } else { self.cache << n };
        Ok(())
    }

    /// Skip a field without constructing its value.
    ///
    /// # Errors
    /// Returns an error if the packet ends inside the field.
    pub fn ignore_bits(&mut self, n: u32) -> Result<()> {
        if n <= self.available {
            return self.consume_bits(n);
        }
        let rest = n - self.available;
        self.bytes = self
            .bytes
            .get((rest / 8) as usize..)
            .ok_or(Error::UnexpectedEof)?;
        self.available = 0;
        self.cache = 0;
        self.read_bits_leq32(rest % 8).map(drop)
    }

    /// Discard padding through the next byte boundary.
    pub fn realign(&mut self) {
        self.cache <<= self.available % 8;
        self.available &= !7;
    }

    /// Read a field of at most 32 bits. A zero-width field is zero.
    ///
    /// # Errors
    /// Returns an error on an invalid width or truncated field.
    #[inline]
    pub fn read_bits_leq32(&mut self, n: u32) -> Result<u32> {
        if n > 32 {
            return Err(Error::LimitError("field wider than 32 bits"));
        }
        if n == 0 {
            return Ok(0);
        }
        if self.available < n {
            self.refill();
        }
        let value = self.cache >> (64 - n);
        self.consume_bits(n)?;
        Ok(value as u32)
    }

    /// Read a field of at most 64 bits, including an unaligned full word.
    ///
    /// # Errors
    /// Returns an error on an invalid width or truncated field.
    #[inline]
    pub fn read_bits_leq64(&mut self, n: u32) -> Result<u64> {
        if n <= 32 {
            return self.read_bits_leq32(n).map(u64::from);
        }
        let hi = self.read_bits_leq32(n - 32)?;
        let lo = self.read_bits_leq32(32)?;
        Ok((u64::from(hi) << 32) | u64::from(lo))
    }

    /// Read a two's-complement field and extend the sign to 32 bits.
    ///
    /// # Errors
    /// Returns an error on an invalid width or truncated field.
    #[inline]
    pub fn read_bits_leq32_signed(&mut self, n: u32) -> Result<i32> {
        let value = self.read_bits_leq32(n)? as i32;
        let shift = 32 - n.max(1);
        Ok((value << shift) >> shift)
    }

    /// Read a two's-complement field and extend the sign to 64 bits.
    ///
    /// # Errors
    /// Returns an error on an invalid width or truncated field.
    pub fn read_bits_leq64_signed(&mut self, n: u32) -> Result<i64> {
        let value = self.read_bits_leq64(n)? as i64;
        let shift = 64 - n.max(1);
        Ok((value << shift) >> shift)
    }

    /// Read a binary digit.
    ///
    /// # Errors
    /// Returns an error at end of packet.
    #[inline]
    pub fn read_bit(&mut self) -> Result<u32> {
        self.read_bits_leq32(1)
    }

    /// Read a flag.
    ///
    /// # Errors
    /// Returns an error at end of packet.
    #[inline]
    pub fn read_bool(&mut self) -> Result<bool> {
        Ok(self.read_bit()? != 0)
    }

    /// Count zeros through a terminating one, capped at `u32::MAX` zeros.
    ///
    /// # Errors
    /// Returns an error if the packet ends before the terminator or cap.
    #[inline]
    pub fn read_unary_zeros(&mut self) -> Result<u32> {
        self.unary(0, u32::MAX)
    }

    /// Count ones through a terminating zero, capped at `u32::MAX` ones.
    ///
    /// # Errors
    /// Returns an error if the packet ends before the terminator or cap.
    pub fn read_unary_ones(&mut self) -> Result<u32> {
        self.unary(u64::MAX, u32::MAX)
    }

    /// Count at most `limit` zeros. No terminator is consumed at the limit.
    ///
    /// # Errors
    /// Returns an error if the packet ends before the code is complete.
    pub fn read_unary_zeros_capped(&mut self, limit: u32) -> Result<u32> {
        self.unary(0, limit)
    }

    /// Count at most `limit` ones. No terminator is consumed at the limit.
    ///
    /// # Errors
    /// Returns an error if the packet ends before the code is complete.
    pub fn read_unary_ones_capped(&mut self, limit: u32) -> Result<u32> {
        self.unary(u64::MAX, limit)
    }

    #[inline]
    fn unary(&mut self, invert: u64, limit: u32) -> Result<u32> {
        let mut count = 0;
        while count < limit {
            if self.available == 0 {
                self.prefetch_buffered_bits(1)?;
            }
            // Complementing turns a run of ones into the same leading-zero
            // problem. Never count the zero padding below the valid bits.
            let run = (self.cache ^ invert)
                .leading_zeros()
                .min(self.available)
                .min(limit - count);
            count += run;
            let terminated = run < self.available && count < limit;
            self.consume_bits(run + u32::from(terminated))?;
            if terminated {
                break;
            }
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_field_across_word_boundaries() -> Result<()> {
        let data = 0x801f_a560_9987_4321_1ff1_22f0_1234_5678_u128;
        let bytes = data.to_be_bytes();
        for offset in 0..=64 {
            for width in 0..=64 {
                let mut bits = BitReader::new(&bytes);
                bits.ignore_bits(offset)?;
                bits.prefetch_buffered_bits(32)?;
                let mask = (1_u128 << width) - 1;
                let expected = (data >> (128 - offset - width).min(127)) & mask;
                assert_eq!(u128::from(bits.read_bits_leq64(width)?), expected);
                assert_eq!(bits.bits_left(), u64::from(128 - offset - width));
            }
        }
        Ok(())
    }

    #[test]
    fn unary_crosses_words_and_stops_at_escape() -> Result<()> {
        let mut bits = BitReader::new(&[0, 0, 0, 0, 0, 0, 0, 0, 0x7f, 0xf8]);
        assert_eq!(bits.read_unary_zeros()?, 65);
        assert_eq!(bits.read_unary_ones_capped(9)?, 9);
        assert_eq!(bits.read_unary_ones()?, 2);
        assert_eq!(bits.read_unary_zeros(), Err(Error::UnexpectedEof));
        Ok(())
    }

    #[test]
    fn signed_alignment_and_short_tail() -> Result<()> {
        let mut bits = BitReader::new(&[0xa1, 0x80]);
        assert_eq!(bits.read_bits_leq32_signed(3)?, -3);
        bits.realign();
        bits.prefetch_buffered_bits(32)?;
        assert_eq!(bits.get_bits(), 1 << 63);
        assert_eq!(bits.consume_bits(9), Err(Error::UnexpectedEof));
        assert_eq!(bits.read_bits_leq64_signed(8)?, -128);
        assert_eq!(bits.read_bool(), Err(Error::UnexpectedEof));
        Ok(())
    }
}
