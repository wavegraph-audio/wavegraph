/// Maximum harmonic and table geometry for one pitch range. Every frame packs
/// these levels in order. Even the highest notes have 32 points per cycle.
#[derive(Clone, Copy, Debug)]
pub(super) struct Level {
    offset: u16,
    shift: u8,
    mask: u8,
    index: u8,
}

impl Level {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Every harmonic limit below is positive."
    )]
    const fn new(index: u8, offset: u16, bits: u8, harmonics: u32) -> (Self, u32) {
        // Only pitch selection needs the step limit. Each voice keeps the
        // row index for compressed banks or the point offset for raw banks.
        let level = Self {
            index,
            offset,
            shift: 24 - bits,
            mask: u8::MAX >> (8 - bits),
        };
        (level, (u32::MAX / 2) / harmonics)
    }

    pub(super) fn for_step(step: u32) -> Self {
        LEVELS
            .into_iter()
            .find(|&(_, max_step)| step <= max_step)
            .unwrap_or(LEVELS[5])
            .0
    }
}

const LEVELS: [(Level, u32); 6] = [
    Level::new(0, 0, 8, 63),
    Level::new(1, 256, 7, 31),
    Level::new(2, 384, 6, 15),
    Level::new(3, 448, 5, 7),
    Level::new(4, 480, 5, 3),
    Level::new(5, 512, 5, 1),
];
const FRAME_BYTES: usize = 544 / 2 * 3;

/// A borrowed bank of 1–256 single-cycle frames with six harmonic levels per frame.
/// The default layout uses packed PCM bytes. WTD1 banks use aligned
/// `u32` words, so the compiler specializes lookup for the entire instrument.
#[derive(Clone, Copy, Debug)]
pub struct Bank<'a, W = u8> {
    data: &'a [W],
    pub(super) last: u8,
    organ_response: bool,
}

impl<'a> Bank<'a> {
    /// Borrow the original packed 12-bit frames, including all harmonic levels.
    #[must_use]
    pub const fn as_packed12(&self) -> &'a [u8] {
        self.data
    }

    /// Borrow the packed signed 12-bit PCM produced by `tools/import_bank.py`.
    /// Returns `None` for empty, partial or oversized banks.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, reason = "Validated 1–256 frames.")]
    pub const fn from_packed12(bytes: &'a [u8]) -> Option<Self> {
        let (frames, tail) = bytes.as_chunks::<FRAME_BYTES>();
        if !tail.is_empty() || frames.is_empty() || frames.len() > 256 {
            return None;
        }
        Some(Self {
            data: bytes,
            last: frames.len().saturating_sub(1) as u8,
            organ_response: false,
        })
    }
}

impl<'a> Bank<'a, u32> {
    /// Borrow a WTD1 bank. Check every cycle's extent once so lookup can
    /// read two aligned words even at the final point. Returns `None` for
    /// an invalid header, missing guard, or out-of-bounds directory entry.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "1–256 frames, 14-bit word offsets, and 256 points per cycle at most."
    )]
    pub const fn from_delta12(data: &'a [u32]) -> Option<Self> {
        if data.len() < 3 || data[0] != u32::from_le_bytes(*b"WTD1") {
            return None;
        }
        let count = data[1];
        if count == 0 || count > 256 {
            return None;
        }
        let start = 2 + count as usize * 6;
        let end = data.len() - 1;
        if end < start || data[end] != 0 {
            return None;
        }
        let mut at = 2;
        while at < start {
            let entry = data[at];
            let anchor = (entry >> 18) as usize;
            let delta = ((entry >> 4) & 0x3fff) as usize;
            let width = (entry & 15) as usize;
            // The fundamental stores only its first half. Round its last
            // partial word up before checking the lookahead word.
            let points = [256_usize, 128, 64, 32, 32, 16][(at - 2) % 6];
            if anchor < start
                || anchor + points * 12 / 32 > end
                || width >= 12
                || (width == 0 && delta != 0)
                || (width != 0 && (delta < start || delta + (points * width).div_ceil(32) > end))
            {
                return None;
            }
            at += 1;
        }
        Some(Self {
            data,
            last: (count - 1) as u8,
            organ_response: false,
        })
    }
}

// Read two consecutive values with two aligned loads. On the FM-1 each
// unaligned load would need four byte loads and a shift-and-merge sequence.
#[inline(always)]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Validated row ranges and 1–12 bit fields."
)]
fn pair(words: &[u32], start: usize, bits: usize, point: usize, wrap: bool) -> (i32, i32) {
    // A pair spans at most 24 bits. For an offset s in 0..32, take
    // 32-s low bits from this word and the remaining bits from the next.
    // Split the left shift into two to avoid shifting by 32 when s = 0.
    let bit = point * bits;
    let at = start + bit / 32;
    let shift = bit & 31;
    let a = (words[at] >> shift) | ((words[at + 1] << 1) << (31 - shift));
    let b = if wrap { words[start] } else { a >> bits };
    // Move the sign bit to bit 31, then shift back with sign extension.
    let shift = 32 - bits;
    let signed = |value: u32| (value << shift).cast_signed() >> shift;
    (signed(a), signed(b))
}

impl<W: Copy> Bank<'_, W> {
    /// Use the organ touch response for these frames. Velocities through 32
    /// keep their original gain. A full strike has the gain of velocity 64.
    /// Packed PCM stores only the cycles, so reapply this when loading a copy.
    #[must_use]
    pub const fn with_organ_response(mut self) -> Self {
        self.organ_response = true;
        self
    }

    pub(super) fn gain(self, velocity: u8) -> f32 {
        // Keep the bottom quarter of the keyboard's velocity range intact.
        // For the organs, map the remaining 95 steps onto 32 units of gain.
        // The line from (32, 32) to (127, 64) leaves 20*log10(127/64),
        // about 6 dB, for hard chord attacks. Keep the fractional part so
        // every harder strike still raises the level.
        let v = f32::from(velocity);
        let level = if self.organ_response && velocity > 32 {
            32.0 + (v - 32.0) * ((64.0 - 32.0) / (127.0 - 32.0))
        } else {
            v
        };

        // Normalize velocity and Q15 samples, reserving a quarter of the
        // output range per voice even when all four phases line up.
        level / (127.0 * 4.0 * 32768.0)
    }

    // Position is a frame index with eight fractional bits. Interpolate phase
    // across each cycle's seam, and clamp frame lookup at the end of the bank.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Validated frame and level geometry; interpolation products fit i32."
    )]
    pub(super) fn sample(self, level: Level, phase: u32, position: u16) -> i32
    where
        W: ReadCycle,
    {
        let index = usize::from(position >> 8);
        // Keep the cycle index and eight interpolation bits in one shift.
        let phase = phase >> level.shift;
        let point = (phase >> 8) as usize;
        let next = (point + 1) & usize::from(level.mask);
        let phase_frac = i32::from(phase.to_le_bytes()[0]);
        // Share the phase calculation between frames. Direct calls keep
        // the FM-1 from passing a closure through the stack on every read.
        let (a0, a1) = W::endpoints(self.data, index, level, point, next);
        let a = lerp(a0, a1, phase_frac);
        let fraction = i32::from(position & 255);
        if fraction == 0 {
            a
        } else {
            let (b0, b1) = W::endpoints(self.data, index + 1, level, point, next);
            lerp(a, lerp(b0, b1, phase_frac), fraction)
        }
    }
}

pub(super) trait ReadCycle: Copy {
    fn endpoints(
        data: &[Self],
        frame: usize,
        level: Level,
        point: usize,
        next: usize,
    ) -> (i32, i32);
}

impl ReadCycle for u32 {
    #[inline(always)]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Validated directory and signed PCM endpoints."
    )]
    fn endpoints(
        data: &[u32],
        frame: usize,
        level: Level,
        point: usize,
        next: usize,
    ) -> (i32, i32) {
        let entry = data[2 + frame * 6 + usize::from(level.index)];
        // For the fundamental, the second half is the negative of
        // the first. At either half-cycle seam only one endpoint
        // changes sign. Reconstruct both before rounding the lerp.
        let sign = if level.index == 5 { 16 } else { 0 };
        let wrap = next & !sign == 0;
        let stored = point & !sign;
        let (mut a, mut b) = pair(data, (entry >> 18) as usize, 12, stored, wrap);
        let width = (entry & 15) as usize;
        if width != 0 {
            let delta = ((entry >> 4) & 0x3fff) as usize;
            let (da, db) = pair(data, delta, width, stored, wrap);
            a += da;
            b += db;
        }
        // A signed 12-bit point needs four more bits for Q15.
        (
            if point & sign == 0 { a << 4 } else { -a << 4 },
            if next & sign == 0 { b << 4 } else { -b << 4 },
        )
    }
}

impl ReadCycle for u8 {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "At most 544 points per frame."
    )]
    fn endpoints(data: &[u8], frame: usize, level: Level, point: usize, next: usize) -> (i32, i32) {
        let frame = &data.as_chunks::<FRAME_BYTES>().0[frame];
        let read = |point: usize| {
            let sample = usize::from(level.offset) + point;
            let byte = sample + sample / 2;
            let word = i16::from_le_bytes([frame[byte], frame[byte + 1]]);
            // Expand the even (low 12 bits) or odd (high 12 bits) sample to Q15.
            i32::from(if sample & 1 == 0 {
                word << 4
            } else {
                word & !15
            })
        };
        (read(point), read(next))
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "A difference of signed PCM16 endpoints times 255 fits i32."
)]
fn lerp(a: i32, b: i32, fraction: i32) -> i32 {
    a + (((b - a) * fraction) >> 8)
}

/// Two 64-frame WaveEdit Online banks, resonant saw first and vocal formants second.
pub static BANKS: [Bank<'static>; 2] = [
    Bank::from_packed12(include_bytes!("../banks/reso-saw.wt12"))
        .expect("complete resonant frames"),
    Bank::from_packed12(include_bytes!("../banks/vocal-formants.wt12"))
        .expect("complete vocal frames"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "compact")]
    #[test]
    fn compact_cycles_match_every_point_and_interpolate_through_both_seams() {
        for (bytes, raw) in crate::COMPACT_BANKS.into_iter().zip(crate::FACTORY_BANKS) {
            let compact = Bank::from_delta12(bytes).expect("complete WTD1");
            assert_eq!(compact.last, raw.last);
            for (level, _) in LEVELS {
                for point in 0..=level.mask {
                    for frame in 0..=raw.last {
                        for fraction in [0_u8, 127, 255] {
                            let phase =
                                u32::from(u16::from_be_bytes([point, fraction])) << level.shift;
                            let position = u16::from_be_bytes([
                                frame,
                                if frame == raw.last { 0 } else { fraction },
                            ]);
                            assert_eq!(
                                compact.sample(level, phase, position),
                                raw.sample(level, phase, position),
                                "level {}, point {point}, frame {frame}, fraction {fraction}",
                                level.index,
                            );
                        }
                    }
                }
            }
        }
    }

    #[cfg(feature = "compact")]
    #[test]
    fn reject_incomplete_and_out_of_range_cycles() {
        let bytes = crate::COMPACT_BANKS[0];
        for end in 0..bytes.len() {
            assert!(Bank::from_delta12(&bytes[..end]).is_none());
        }
        let mut bad = [0; crate::COMPACT_BANKS[0].len()];
        for entry in [
            0,
            u32::MAX,
            0xfffc_0000,
            0x0043_fff1,
            0x0040_000c,
            0x0040_0010,
        ] {
            bad.copy_from_slice(bytes);
            bad[2] = entry;
            assert!(Bank::from_delta12(&bad).is_none());
        }
    }

    #[test]
    fn only_organ_banks_reduce_hard_strikes_and_every_step_still_counts() {
        let linear = Bank::from_packed12(&[0; FRAME_BYTES]).expect("one frame");
        let [house, analog, saw, vocal] = crate::FACTORY_BANKS;
        for velocity in 0..=127 {
            let original = linear.gain(velocity);
            assert_eq!(saw.gain(velocity), original);
            assert_eq!(vocal.gain(velocity), original);
            for organ in [house, analog] {
                let gain = organ.gain(velocity);
                if velocity <= 32 {
                    assert_eq!(gain, original);
                } else {
                    assert!(gain < original);
                    assert!(gain > organ.gain(velocity - 1));
                }
                if velocity == 127 {
                    assert_eq!(gain, linear.gain(64));
                }
            }
        }
    }

    #[test]
    fn packed_samples_interpolate_through_the_wrap_and_across_frames() {
        let mut pcm = [0; FRAME_BYTES * 2];
        // First cycle falls from +32752 on the last sample to -32768 on the first.
        pcm[1] = 8;
        pcm[382] = 0xf0;
        pcm[383] = 0x7f;
        let bank = Bank::from_packed12(&pcm).expect("two frames");
        let level = Level::for_step(1);
        assert_eq!(bank.sample(level, 0, 0), -32768);
        assert_eq!(bank.sample(level, 0xff00_0000, 0), 32752);
        assert_eq!(bank.sample(level, 0xff80_0000, 0), -8);
        assert_eq!(bank.sample(level, 0, 128), -16384);
        assert_eq!(bank.sample(level, 0, 256), 0);
    }

    #[test]
    fn brighter_levels_stop_before_their_last_partial_reaches_nyquist() {
        for (i, levels) in LEVELS.windows(2).enumerate() {
            let boundary = levels[0].1;
            assert_eq!(Level::for_step(boundary).offset, LEVELS[i].0.offset);
            assert_eq!(
                Level::for_step(boundary.saturating_add(1)).offset,
                levels[1].0.offset
            );
        }
    }
}
