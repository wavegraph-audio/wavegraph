// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

/// A 33-bit predictor must keep the full side values even after their
/// restored samples replace the low words in the output plane.
#[test]
fn wide_predictors_keep_side_history_at_full_precision() -> Result<()> {
    for n in 0u8..=32 {
        let order = usize::from(n);
        let mut data = [0u8; 256];
        let mut pos = 0usize;
        let mut write = |value: i64, bits: usize| {
            for bit in (0..bits).rev() {
                if (value >> bit) & 1 != 0 {
                    data[pos / 8] |= 0x80 >> (pos % 8);
                }
                pos += 1;
            }
        };

        // Each of the first two pairs has identical low words and opposite
        // sign bits. Include both endpoints of the signed 33-bit range.
        let pattern = [-(1i64 << 32), 0, -1, (1i64 << 32) - 1, 7, -19];
        let mut expected = [0i64; 96];
        let kind = if order == 0 {
            SubFrameType::FixedLinear(0)
        } else {
            for (i, value) in expected[..order].iter_mut().enumerate() {
                *value = pattern[i % pattern.len()];
                write(*value, 33);
            }
            // Three-bit LPC coefficients, shift one. The oldest tap
            // is 2 and the rest are 0, so x[i] = x[i - order].
            write(2, 4);
            write(1, 5);
            for _ in 1..order {
                write(0, 3);
            }
            write(2, 3);
            for i in order..expected.len() {
                expected[i] = expected[i - order];
            }
            SubFrameType::Linear(u32::from(n))
        };

        // One escaped partition of zero residuals, then a marker.
        write(0, 6);
        write(15, 4);
        write(0, 5);
        write(0x95, 8);

        let mut bs = FrameBits::new(&data);
        let mut plane = [i32::MAX; 96];
        let mut next = 0;
        read_wide_side(&mut bs, kind, &mut plane, &mut |i, value| {
            assert_eq!(i, next);
            assert_eq!(value, expected[i], "order {order}, sample {i}");
            next += 1;
            123
        })?;
        assert_eq!(next, expected.len());
        assert_eq!(plane, [123; 96]);
        assert_eq!(bs.bits.read_bits_leq32(8)?, 0x95);
    }
    Ok(())
}

#[test]
fn wide_prediction_rejects_both_out_of_range_endpoints() {
    // Order one repeats the 33-bit warm-up. A single residual of +1
    // at the maximum or -1 at the minimum must fail before narrowing.
    for data in [[0x7f, 0xff, 0xff, 0xff, 0x80, 4], [0x80, 0, 0, 0, 0, 8]] {
        let mut plane = [0; 2];
        let result = read_wide_side(
            &mut FrameBits::new(&data),
            SubFrameType::FixedLinear(1),
            &mut plane,
            &mut |_, value| low_word(value),
        );
        assert_eq!(
            result,
            Err(Error::DecodeError("flac: invalid 33-bit side sample"))
        );
    }
}

/// Compare every alignment and both Rice parameter widths with a bit-at-a-time encoder.
/// A following marker catches reads past the last residual of a partition.
#[test]
fn rice_partition_boundaries() -> Result<()> {
    for width in [4, 5] {
        for k in 0..(1u32 << width) - 1 {
            for offset in 0u32..64 {
                let mut data = [0u8; 64];
                let mut pos = offset as usize;
                let mut write = |value: u32, bits: u32| {
                    for bit in (0..bits).rev() {
                        if bit < 32 && (value >> bit) & 1 != 0 {
                            data[pos / 8] |= 0x80 >> (pos % 8);
                        }
                        pos += 1;
                    }
                };

                // Include an exactly 32-bit code, a code crossing the word boundary, and
                // a long unary prefix. Limit the quotient so the folded value fits in u32.
                write(k, width);
                let mut expected = [0; 6];
                for (value, q) in expected.iter_mut().zip([0, 1, 31 - k, 32 - k, 129, 0]) {
                    let q = q.min((u32::MAX - (1 << k)) >> k);
                    let r = (0xaaaa_aaab ^ q) & ((1 << k) - 1);
                    write(1, q + 1);
                    write(r, k);
                    *value = rice_signed_to_i32((q << k) | r);
                }
                write(0x95, 8);

                let mut bs = FrameBits::new(&data[..pos.div_ceil(8)]);
                bs.bits.ignore_bits(offset)?;
                let mut actual = [0; 6];
                decode_rice_partition(&mut bs, width, &mut actual)?;
                assert_eq!(actual, expected);
                assert_eq!(bs.bits.read_bits_leq32(8)?, 0x95);
            }
        }
    }
    Ok(())
}

#[test]
fn rice_handoff_preserves_unaligned_packet_tails() -> Result<()> {
    // Vary the address, the bit offset in the first byte, and the
    // number of trailing bytes after the last aligned word separately.
    for start in 0..4 {
        for len in 12..16 {
            let mut storage = [0xff; 19];
            let data = &mut storage[start..start + len];
            data[len - 1] = 0x95;
            for skip in 0..8 {
                let mut bs = FrameBits::new(data);
                bs.bits.ignore_bits(skip)?;
                // With k = 0, every one bit is a complete zero residual.
                // Leave the last byte for the next partition.
                let mut samples = [-1; 112];
                let decoded = &mut samples[..8 * (len - 1) - skip as usize];
                bs.read_rice(0, decoded)?;
                assert!(decoded.iter().all(|&s| s == 0));
                assert_eq!(bs.bits.bits_left(), 8);
                assert_eq!(bs.bits.read_bits_leq32(8)?, 0x95);
            }
        }
    }
    Ok(())
}

#[test]
fn rice_resumes_at_the_first_unwritten_sample() -> Result<()> {
    // With k = 0, each one alone codes zero. Four zero bytes followed
    // by a one form a 33-bit code for folded value 32, or residual +16.
    // After the first long code, 63 one-bit codes let the word loop
    // resume before the second long code and the final short tail.
    let mut data = [0xff; 19];
    data[0] = 0x0f; // Four parameter bits and four zero residuals.
    data[1..5].fill(0);
    data[13..17].fill(0);
    data[18] = 0x95;

    let mut bs = FrameBits::new(&data);
    let mut samples = [-1; 4 + 64 + 8];
    decode_rice_partition(&mut bs, 4, &mut samples)?;
    let mut expected = [0; 4 + 64 + 8];
    expected[4] = 16;
    expected[4 + 64] = 16;
    assert_eq!(samples, expected);
    assert_eq!(bs.bits.read_bits_leq32(8)?, 0x95);
    Ok(())
}

#[test]
fn rice_rejects_truncated_codes() {
    // No stop bit, then a stop bit followed by only three of four remainder bits.
    for data in [&[0u8; 16][..], &[0x48][..]] {
        let mut bs = FrameBits::new(data);
        assert!(decode_rice_partition(&mut bs, 4, &mut [0]).is_err());
    }
}

/// Compare the finite differences against the prediction polynomials in RFC 9639, Table 20.
#[test]
fn fixed_orders_wrap_exactly() {
    let taps: &[&[i64]] = &[&[], &[1], &[-1, 2], &[1, -3, 3], &[-1, 4, -6, 4]];
    for (order, &coeffs) in taps.iter().enumerate() {
        let mut samples = [i32::MIN, i32::MAX, -1, 2, 0, 0, -7, i32::MAX, 42, 5];
        let mut expected = samples;
        for i in order..expected.len() {
            let prediction = coeffs
                .iter()
                .zip(&expected[i - order..i])
                .map(|(&c, &v)| c * i64::from(v))
                .sum::<i64>();
            expected[i] = low_word(prediction + i64::from(expected[i]));
        }
        fixed_predict(u32::try_from(order).expect("order <= 4"), &mut samples);
        assert_eq!(samples, expected);
    }
}

/// Compare padded and exact orders with the direct recurrence. Large opposing
/// products exercise the wide accumulator before the arithmetic right shift.
#[test]
fn lpc_orders_preserve_wide_products() {
    fn check<const N: usize>(order: usize) {
        let mut coeffs = [0; N];
        for (i, coeff) in coeffs[N - order..].iter_mut().enumerate() {
            *coeff = if i % 2 == 0 { -16384 } else { 16383 };
        }
        let mut samples = core::array::from_fn::<_, 64, _>(|i| {
            (i32::try_from(i).expect("index < 64") + 1) * 250_001
        });
        let mut expected = samples;
        for i in order..expected.len() {
            let mut sum = 0i64;
            for j in 0..order {
                sum += i64::from(coeffs[N - 1 - j]) * i64::from(expected[i - 1 - j]);
            }
            expected[i] = low_word(i64::from(expected[i]) + (sum >> 15));
        }
        lpc_predict(order, &coeffs, 15, &mut samples);
        assert_eq!(samples, expected);
    }

    for order in 1..=32 {
        match order {
            1..=4 => check::<4>(order),
            5..=6 => check::<6>(order),
            7..=8 => check::<8>(order),
            9..=10 => check::<10>(order),
            11..=12 => check::<12>(order),
            _ => check::<32>(order),
        }
    }
}

#[test]
fn rejects_out_of_range_residuals() {
    // Five-bit Rice parameter k = 30. A quotient of 3 and an all-ones
    // remainder decodes to i32::MIN. Quotient 4 would overflow the word.
    for data in [[0xf0, 0xff, 0xff, 0xff, 0xfe], [0xf0, 0x40, 0, 0, 0]] {
        let mut bs = FrameBits::new(&data);
        assert!(matches!(
            decode_rice_partition(&mut bs, 5, &mut [0]),
            Err(Error::DecodeError(_))
        ));
    }
}

#[test]
fn escaped_residuals_and_partition_limits() -> Result<()> {
    let mut zeros = [123; 16];
    let mut bs = FrameBits::new(&[0xf0, 0x40]);
    decode_rice_partition(&mut bs, 4, &mut zeros)?;
    assert_eq!(zeros, [0; 16]);
    assert_eq!(bs.bits.read_bit()?, 1);

    // Four bits of escape, five bits for width three, then -4 and 3.
    let mut values = [0; 2];
    let mut bs = FrameBits::new(&[0xf1, 0xc6]);
    decode_rice_partition(&mut bs, 4, &mut values)?;
    assert_eq!(values, [-4, 3]);

    // A partition order of 2 gives four partitions. Reject a warm-up
    // longer than the partition and a block that cannot divide evenly.
    assert!(residual_layout(&mut BitReader::new(&[8]), 5, 16).is_err());
    assert!(residual_layout(&mut BitReader::new(&[8]), 0, 17).is_err());

    // FFmpeg can fill a partition with just the predictor's warm-up.
    // Two four-sample partitions with k = 0 each. Only the second
    // has residuals, encoded as four consecutive one-bit codes.
    let mut block = [1, 2, 3, 4, 9, 9, 9, 9];
    let mut bs = FrameBits::new(&[0x04, 0x03, 0xc0]);
    decode_residual(&mut bs, 4, &mut block)?;
    assert_eq!(block, [1, 2, 3, 4, 0, 0, 0, 0]);
    assert_eq!(bs.bits.bits_left(), 6);
    Ok(())
}

#[test]
fn four_bit_pcm_at_maximum_channel_count() -> Result<()> {
    // Inherit both the uncommon rate and sample depth from STREAMINFO.
    let info = FlacStreamInfo {
        block_len_min: 16,
        block_len_max: 16,
        frame_byte_len_min: 0,
        frame_byte_len_max: 0,
        sample_rate: 1_048_575,
        channels: 8,
        bits_per_sample: 4,
        n_samples: None,
        md5: None,
    };
    let mut decoder = FlacFrameDecoder::try_new(&info)?;
    let mut frame = [0u8; 21];
    frame[..6].copy_from_slice(&[0xff, 0xf8, 0x60, 0x70, 0, 15]);
    frame[6] = crate::crc::header_crc(&frame[..6]);
    // Each pair contains two constant subframes, with eight header bits
    // followed by four signed sample bits for each. The samples are -8 and 7.
    for pair in frame[7..19].as_chunks_mut::<3>().0 {
        pair.copy_from_slice(&[0x00, 0x80, 0x07]);
    }
    let mut crc = Crc16Ansi::new(0);
    crc.process_buf_bytes(&frame[..19]);
    frame[19..].copy_from_slice(&crc.crc().to_be_bytes());

    let mut out = [[0; 16]; 8];
    assert_eq!(
        decoder.decode_into(&frame, &mut out.each_mut().map(|p| &mut p[..]))?,
        16
    );
    for pair in out.as_chunks::<2>().0 {
        assert_eq!(*pair, [[i32::MIN; 16], [7 << 28; 16]]);
    }
    Ok(())
}
