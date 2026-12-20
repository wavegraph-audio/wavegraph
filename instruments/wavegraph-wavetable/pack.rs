//! Encode signed 12-bit wavetable cycles for random access in flash.
//!
//! Neighboring frames often share most of their low harmonics. For each
//! harmonic limit, keep a few cycles at full width and encode the other
//! cycles as differences from one of these anchors. One lookup can then
//! recover any phase without decoding earlier frames or chasing a chain.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "At most 64 frames of 544 signed 12-bit samples. Differences fit i16."
)]

const POINTS: [usize; 6] = [256, 128, 64, 32, 32, 32];
const PCM_BITS: usize = 12;

/// Write the frame-major WTD1 directory followed by word-aligned cycles.
pub(super) fn bank(source: &[u8]) -> Vec<u8> {
    let stride = POINTS.iter().sum::<usize>() * PCM_BITS / 8;
    let count = source.len() / stride;
    assert!(matches!(count, 2 | 64) && source.len() == count * stride);
    let mut bytes = b"WTD1".to_vec();
    bytes.extend_from_slice(
        &u32::try_from(count)
            .expect("factory frame count")
            .to_le_bytes(),
    );
    bytes.resize(8 + count * POINTS.len() * 4, 0);

    // Group equal-length cycles for comparison, retaining the original
    // frame order in the directory so every scan position stays valid.
    let mut start = 0;
    for (level, points) in POINTS.into_iter().enumerate() {
        let end = start + points * PCM_BITS / 8;
        let cycles: Vec<_> = source
            .chunks_exact(stride)
            .map(|frame| unpack(&frame[start..end], level == POINTS.len() - 1))
            .collect();
        let anchors = choose(&cycles);
        let mut offsets = vec![0; count];

        // Emit shared anchors first. The remaining rows may name an anchor
        // on either side of them in the original frame order.
        for (i, &a) in anchors.iter().enumerate() {
            if i == a {
                offsets[i] = write(&mut bytes, PCM_BITS, cycles[i].iter().copied());
            }
        }
        for (i, &a) in anchors.iter().enumerate() {
            let delta = || cycles[i].iter().zip(&cycles[a]).map(|(x, y)| x - y);
            let bits = width(delta());
            let offset = if bits == 0 {
                0
            } else {
                write(&mut bytes, bits, delta())
            };

            // Two 14-bit offsets in 32-bit words address up to 64 KiB.
            // The low nibble is zero for an anchor or an identical cycle.
            let entry =
                (offsets[a] << 18) | (offset << 4) | u32::try_from(bits).expect("sample width");
            let at = 8 + 4 * (i * POINTS.len() + level);
            bytes[at..at + 4].copy_from_slice(&entry.to_le_bytes());
        }
        start = end;
    }

    // The bit reader can fetch the following word even at the last point.
    bytes.extend_from_slice(&[0; 4]);
    bytes
}

fn unpack(bytes: &[u8], fundamental: bool) -> Vec<i16> {
    // Each little-endian triple holds the even sample in bits 0..11
    // and the odd sample in bits 12..23. Shift through the sign bit.
    let (pairs, tail) = bytes.as_chunks::<3>();
    assert!(tail.is_empty());
    let mut cycle: Vec<_> = pairs
        .iter()
        .flat_map(|pair| {
            [
                i16::from_le_bytes([pair[0], pair[1]]) << 4 >> 4,
                i16::from_le_bytes([pair[1], pair[2]]) >> 4,
            ]
        })
        .collect();

    // The last level has just the fundamental. Advancing half a turn
    // negates a sinusoid. Verify that quantization preserved this identity
    // before dropping the second half of the cycle.
    if fundamental {
        let (first, second) = cycle.split_at(cycle.len() / 2);
        assert!(first.iter().zip(second).all(|(&a, &b)| a == -b));
        cycle.truncate(cycle.len() / 2);
    }
    cycle
}

fn width(deltas: impl Iterator<Item = i16>) -> usize {
    // A w-bit signed difference d lies in [-2^(w-1), 2^(w-1)-1].
    // Complementing negative d gives -1-d, whose magnitude needs the
    // same w-1 low bits. An all-zero stream needs no payload at all.
    let mut width = 0;
    for d in deltas.filter(|&d| d != 0) {
        let magnitude = if d < 0 { !d } else { d };
        width = width.max(1 + i16::BITS - magnitude.leading_zeros());
    }
    usize::try_from(width).expect("at most 13 bits")
}

/// Greedily add the anchor with the largest net saving in whole words.
/// An uncompressed cycle remains available wherever a difference costs
/// as much or more. Anchors themselves always remain at full width.
fn choose(cycles: &[Vec<i16>]) -> Vec<usize> {
    let n = cycles.len();
    let words = |bits: usize| (bits * cycles[0].len()).div_ceil(32);
    let raw = words(PCM_BITS);
    let costs: Vec<Vec<_>> = cycles
        .iter()
        .map(|anchor| {
            cycles
                .iter()
                .map(|row| words(width(row.iter().zip(anchor).map(|(x, y)| x - y))))
                .collect()
        })
        .collect();
    let mut cost = vec![raw; n];
    let mut locked = vec![false; n];
    let mut anchors: Vec<_> = (0..n).collect();

    loop {
        // Promoting a compressed row to an anchor costs the difference
        // between its current size and a raw cycle. Count only improvements
        // to other rows that are still free to change anchors.
        let gain = |a: usize| {
            let saved = (0..n)
                .filter(|&i| i != a && !locked[i])
                .map(|i| cost[i].saturating_sub(costs[a][i]))
                .sum::<usize>();
            saved.saturating_sub(raw - cost[a])
        };
        // The organ percussion fades back to the first cycle. Break ties
        // in favor of reading that sustained tone without a residual.
        let Some((saved, a)) = (0..n)
            .filter(|&i| !locked[i])
            .map(|i| (gain(i), i))
            .max_by_key(|&(saved, i)| (saved, n == 2 && i == 0))
        else {
            break;
        };
        if saved == 0 {
            break;
        }

        locked[a] = true;
        anchors[a] = a;
        cost[a] = raw;
        for i in 0..n {
            if !locked[i] && costs[a][i] < cost[i] {
                anchors[i] = a;
                cost[i] = costs[a][i];
            }
        }
    }
    anchors
}

/// Append low bits first and zero-pad the final word. Return the starting
/// word number relative to the beginning of the bank.
fn write(bytes: &mut Vec<u8>, bits: usize, samples: impl Iterator<Item = i16>) -> u32 {
    let offset = u32::try_from(bytes.len() / 4).expect("word offset");
    assert!(offset < 1 << 14 && (1..=PCM_BITS).contains(&bits));
    let mut pending = 0_i64;
    let mut used = 0;
    for sample in samples {
        // Insert at most twelve more bits above at most 31 pending bits.
        // Masking first keeps sign extension out of the following sample.
        pending |= (i64::from(sample) & ((1 << bits) - 1)) << used;
        used += bits;
        if used >= 32 {
            bytes.extend_from_slice(&pending.to_le_bytes()[..4]);
            pending >>= 32;
            used -= 32;
        }
    }
    if used != 0 {
        bytes.extend_from_slice(&pending.to_le_bytes()[..4]);
    }
    offset
}
