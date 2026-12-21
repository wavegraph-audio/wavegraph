//! WGR1 mono one-shots use a fixed predictor and a four-bit Rice
//! parameter every 128 frames. The signed residual mapping and unary
//! quotient follow [RFC 9639, section 9.2.7.2](https://www.rfc-editor.org/rfc/rfc9639#section-9.2.7.2).
//! WGR1 uses all 16 parameter values literally. The stream begins with
//! the magic and a little-endian u32 frame count, then runs most
//! significant bit first with three zero bytes of lookahead at the end.

#[derive(Clone, Copy, Debug)]
pub(super) struct Voice<'a> {
    data: &'a [u8],
    frames: u32,
    frame: u32,
    bit: usize,
    history: [i16; 3],
    k: u8,
}

impl<'a> Voice<'a> {
    pub(super) const fn new(bytes: &'a [u8]) -> Option<Self> {
        let Some((header, data)) = bytes.split_first_chunk::<8>() else {
            return None;
        };
        let [b'W', b'G', b'R', b'1', a, b, c, d] = *header else {
            return None;
        };
        let Some((_, [0, 0, 0])) = data.split_last_chunk::<3>() else {
            return None;
        };
        // Bound the bit cursor, including the lookahead window.
        if data.len() > usize::MAX / 8 {
            return None;
        }
        let frames = u32::from_le_bytes([a, b, c, d]);
        Some(Self {
            data,
            frames,
            frame: frames,
            bit: 0,
            history: [0; 3],
            k: 0,
        })
    }

    pub(super) fn trigger(&mut self) {
        self.frame = 0;
        self.bit = 0;
        self.history = [0; 3];
    }

    pub(super) fn stop(&mut self) {
        self.frame = self.frames;
    }

    pub(super) const fn is_active(&self) -> bool {
        self.frame < self.frames
    }

    // A code can start seven bits into a byte. Reading four bytes
    // leaves at least 25 usable bits for the encoder's 24-bit limit.
    #[inline(always)]
    fn window(&self) -> Option<u32> {
        let word = self.data.get(self.bit / 8..)?.first_chunk::<4>()?;
        Some(u32::from_be_bytes(*word) << (self.bit % 8))
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "The cursor fits the checked stream, k <= 15, and PCM reconstruction keeps the low 16 bits."
    )]
    fn decode(&mut self) -> Option<i16> {
        // Only the code width changes at a group boundary. The last
        // three samples continue to predict the next one across groups.
        if self.frame.is_multiple_of(128) {
            self.k = (self.window()? >> 28) as u8;
            self.bit += 4;
        }

        // The folded residual is q * 2^k + r. Count the q zero bits
        // in one operation, skip the delimiter one, and read k bits
        // of remainder. k = 0 gives a zero mask and no remainder.
        let word = self.window()?;
        let q = word.leading_zeros();
        let k = u32::from(self.k);
        let len = q + 1 + k;
        if len > 24 {
            return None;
        }
        self.bit += len as usize;
        let r = (word >> (32 - len)) & ((1 << k) - 1);
        let folded = (q << k) | r;
        if folded > u32::from(u16::MAX) || self.bit > (self.data.len() - 3) * 8 {
            return None;
        }

        // Even values give nonnegative errors. Odd values give the
        // complement of their upper bits. Restore the sample modulo
        // 2^16, which also reverses an overflowing prediction exactly.
        let error = (folded >> 1).cast_signed() ^ -(folded & 1).cast_signed();
        // Keep the three preceding samples in PCM16 for the history shift.
        // Widen only the predictor arithmetic to avoid a temporary i32 array.
        let [a, b, c] = self.history;
        let prediction = (6 * i32::from(a) - 5 * i32::from(b) + 2 * i32::from(c)) >> 2;
        let sample = (prediction + error) as i16;
        self.history = [sample, a, b];
        self.frame += 1;
        Some(sample)
    }

    #[inline(never)]
    pub(super) fn next_frame(&mut self) -> i16 {
        if !self.is_active() {
            return 0;
        }
        self.decode().unwrap_or_else(|| {
            self.stop();
            0
        })
    }
}
