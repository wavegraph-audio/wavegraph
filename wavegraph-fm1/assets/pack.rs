//! Build the FM-1's lossless WGP1 copy of the WGS1 factory bank.

/// Nearby four-byte MIDI events often repeat a field for many notes. Encode
/// every fourth byte together so these runs are visible to a small LZSS window.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "WGS1 images fit u16. A match spans 3..=18 bytes at distance 1..=4096."
)]
pub(crate) fn encode(image: &[u8]) -> Vec<u8> {
    let mut out = b"WGP1".to_vec();
    let mut flags = 0;
    let mut bit = 0_u8;
    for lane in 0..4 {
        let bytes: Vec<_> = image.iter().skip(lane).step_by(4).copied().collect();
        let n = bytes.len();
        // Choose the cheapest suffix at each position. A literal costs nine
        // bits including its flag, a match costs seventeen. Overlap is legal.
        let mut cost = vec![0; n + 1];
        let mut tokens = vec![(0, 1); n];
        for i in (0..n).rev() {
            cost[i] = 9 + cost[i + 1];
            let limit = (n - i).min(18);
            let mut longest = 2;
            for j in (i.saturating_sub(4096)..i).rev() {
                if longest >= limit {
                    break;
                }
                if bytes[j] != bytes[i] || bytes[j + longest] != bytes[i + longest] {
                    continue;
                }
                let mut len = 1;
                while len < limit && bytes[j + len] == bytes[i + len] {
                    len += 1;
                    if len > longest && 17 + cost[i + len] < cost[i] {
                        cost[i] = 17 + cost[i + len];
                        tokens[i] = (i - j, len);
                    }
                }
                longest = longest.max(len);
            }
        }

        let mut i = 0;
        while i < n {
            if bit == 0 {
                flags = out.len();
                out.push(0);
                bit = 1;
            }
            let (distance, len) = tokens[i];
            if distance == 0 {
                out.push(bytes[i]);
            } else {
                out[flags] |= bit;
                let token = ((len - 3) << 12) | (distance - 1);
                out.extend_from_slice(&u16::try_from(token).expect("4:12 match").to_le_bytes());
            }
            bit <<= 1;
            i += len;
        }
    }
    out
}
