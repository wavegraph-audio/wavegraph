//! Restore the WGS1 image directly into its normal SRAM buffer at boot.

/// WGP1 has four interleaved output lanes, each with its own match window.
/// Each flag byte describes up to eight tokens in low-bit-first order. A
/// clear bit gives a single byte, a set bit gives a little-endian match.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The slice length fits isize. A match distance is at most 4096 lanes of four bytes."
)]
pub(crate) fn decode(src: &[u8], dst: &mut [u8]) -> Option<()> {
    let mut bytes = src.strip_prefix(b"WGP1")?.iter().copied();
    // The extra high bit reaches bit zero after all eight flags are consumed.
    let mut flags = 1_u16;
    for lane in 0..4 {
        let mut i = lane;
        while i < dst.len() {
            if flags == 1 {
                flags = 256 | u16::from(bytes.next()?);
            }
            if flags & 1 == 0 {
                dst[i] = bytes.next()?;
                i += 4;
            } else {
                let token = usize::from(u16::from_le_bytes([bytes.next()?, bytes.next()?]));
                let distance = ((token & 0x0fff) + 1) * 4;
                for _ in 0..(token >> 12) + 3 {
                    let byte = dst[i.checked_sub(distance)?];
                    *dst.get_mut(i)? = byte;
                    i += 4;
                }
            }
            flags >>= 1;
        }
    }
    (bytes.next().is_none() && flags.is_power_of_two()).then_some(())
}
