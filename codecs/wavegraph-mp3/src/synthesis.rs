// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `synthesis` module implements the polyphase synthesis filterbank of the MPEG audio standard.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::excessive_precision,
    reason = "Window indices are bounded by 18 time slots, 32 subbands, and a 16-slot history."
)]

use wavegraph_fft::dct::fixed::dct2_32;

/// Synthesis window D[i], defined in Table B.3 of ISO/IEC 11172-3.
#[allow(clippy::unreadable_literal)]
#[rustfmt::skip]
const SYNTHESIS_D: [f32; 512] = [
     0.000000000, -0.000015259, -0.000015259, -0.000015259,
    -0.000015259, -0.000015259, -0.000015259, -0.000030518,
    -0.000030518, -0.000030518, -0.000030518, -0.000045776,
    -0.000045776, -0.000061035, -0.000061035, -0.000076294,
    -0.000076294, -0.000091553, -0.000106812, -0.000106812,
    -0.000122070, -0.000137329, -0.000152588, -0.000167847,
    -0.000198364, -0.000213623, -0.000244141, -0.000259399,
    -0.000289917, -0.000320435, -0.000366211, -0.000396729,
    -0.000442505, -0.000473022, -0.000534058, -0.000579834,
    -0.000625610, -0.000686646, -0.000747681, -0.000808716,
    -0.000885010, -0.000961304, -0.001037598, -0.001113892,
    -0.001205444, -0.001296997, -0.001388550, -0.001480103,
    -0.001586914, -0.001693726, -0.001785278, -0.001907349,
    -0.002014160, -0.002120972, -0.002243042, -0.002349854,
    -0.002456665, -0.002578735, -0.002685547, -0.002792358,
    -0.002899170, -0.002990723, -0.003082275, -0.003173828,
     0.003250122,  0.003326416,  0.003387451,  0.003433228,
     0.003463745,  0.003479004,  0.003479004,  0.003463745,
     0.003417969,  0.003372192,  0.003280640,  0.003173828,
     0.003051758,  0.002883911,  0.002700806,  0.002487183,
     0.002227783,  0.001937866,  0.001617432,  0.001266479,
     0.000869751,  0.000442505, -0.000030518, -0.000549316,
    -0.001098633, -0.001693726, -0.002334595, -0.003005981,
    -0.003723145, -0.004486084, -0.005294800, -0.006118774,
    -0.007003784, -0.007919312, -0.008865356, -0.009841919,
    -0.010848999, -0.011886597, -0.012939453, -0.014022827,
    -0.015121460, -0.016235352, -0.017349243, -0.018463135,
    -0.019577026, -0.020690918, -0.021789551, -0.022857666,
    -0.023910522, -0.024932861, -0.025909424, -0.026840210,
    -0.027725220, -0.028533936, -0.029281616, -0.029937744,
    -0.030532837, -0.031005859, -0.031387329, -0.031661987,
    -0.031814575, -0.031845093, -0.031738281, -0.031478882,
     0.031082153,  0.030517578,  0.029785156,  0.028884888,
     0.027801514,  0.026535034,  0.025085449,  0.023422241,
     0.021575928,  0.019531250,  0.017257690,  0.014801025,
     0.012115479,  0.009231567,  0.006134033,  0.002822876,
    -0.000686646, -0.004394531, -0.008316040, -0.012420654,
    -0.016708374, -0.021179199, -0.025817871, -0.030609131,
    -0.035552979, -0.040634155, -0.045837402, -0.051132202,
    -0.056533813, -0.061996460, -0.067520142, -0.073059082,
    -0.078628540, -0.084182739, -0.089706421, -0.095169067,
    -0.100540161, -0.105819702, -0.110946655, -0.115921021,
    -0.120697021, -0.125259399, -0.129562378, -0.133590698,
    -0.137298584, -0.140670776, -0.143676758, -0.146255493,
    -0.148422241, -0.150115967, -0.151306152, -0.151962280,
    -0.152069092, -0.151596069, -0.150497437, -0.148773193,
    -0.146362305, -0.143264771, -0.139450073, -0.134887695,
    -0.129577637, -0.123474121, -0.116577148, -0.108856201,
     0.100311279,  0.090927124,  0.080688477,  0.069595337,
     0.057617187,  0.044784546,  0.031082153,  0.016510010,
     0.001068115, -0.015228271, -0.032379150, -0.050354004,
    -0.069168091, -0.088775635, -0.109161377, -0.130310059,
    -0.152206421, -0.174789429, -0.198059082, -0.221984863,
    -0.246505737, -0.271591187, -0.297210693, -0.323318481,
    -0.349868774, -0.376800537, -0.404083252, -0.431655884,
    -0.459472656, -0.487472534, -0.515609741, -0.543823242,
    -0.572036743, -0.600219727, -0.628295898, -0.656219482,
    -0.683914185, -0.711318970, -0.738372803, -0.765029907,
    -0.791213989, -0.816864014, -0.841949463, -0.866363525,
    -0.890090942, -0.913055420, -0.935195923, -0.956481934,
    -0.976852417, -0.996246338, -1.014617920, -1.031936646,
    -1.048156738, -1.063217163, -1.077117920, -1.089782715,
    -1.101211548, -1.111373901, -1.120223999, -1.127746582,
    -1.133926392, -1.138763428, -1.142211914, -1.144287109,
     1.144989014,  1.144287109,  1.142211914,  1.138763428,
     1.133926392,  1.127746582,  1.120223999,  1.111373901,
     1.101211548,  1.089782715,  1.077117920,  1.063217163,
     1.048156738,  1.031936646,  1.014617920,  0.996246338,
     0.976852417,  0.956481934,  0.935195923,  0.913055420,
     0.890090942,  0.866363525,  0.841949463,  0.816864014,
     0.791213989,  0.765029907,  0.738372803,  0.711318970,
     0.683914185,  0.656219482,  0.628295898,  0.600219727,
     0.572036743,  0.543823242,  0.515609741,  0.487472534,
     0.459472656,  0.431655884,  0.404083252,  0.376800537,
     0.349868774,  0.323318481,  0.297210693,  0.271591187,
     0.246505737,  0.221984863,  0.198059082,  0.174789429,
     0.152206421,  0.130310059,  0.109161377,  0.088775635,
     0.069168091,  0.050354004,  0.032379150,  0.015228271,
    -0.001068115, -0.016510010, -0.031082153, -0.044784546,
    -0.057617187, -0.069595337, -0.080688477, -0.090927124,
     0.100311279,  0.108856201,  0.116577148,  0.123474121,
     0.129577637,  0.134887695,  0.139450073,  0.143264771,
     0.146362305,  0.148773193,  0.150497437,  0.151596069,
     0.152069092,  0.151962280,  0.151306152,  0.150115967,
     0.148422241,  0.146255493,  0.143676758,  0.140670776,
     0.137298584,  0.133590698,  0.129562378,  0.125259399,
     0.120697021,  0.115921021,  0.110946655,  0.105819702,
     0.100540161,  0.095169067,  0.089706421,  0.084182739,
     0.078628540,  0.073059082,  0.067520142,  0.061996460,
     0.056533813,  0.051132202,  0.045837402,  0.040634155,
     0.035552979,  0.030609131,  0.025817871,  0.021179199,
     0.016708374,  0.012420654,  0.008316040,  0.004394531,
     0.000686646, -0.002822876, -0.006134033, -0.009231567,
    -0.012115479, -0.014801025, -0.017257690, -0.019531250,
    -0.021575928, -0.023422241, -0.025085449, -0.026535034,
    -0.027801514, -0.028884888, -0.029785156, -0.030517578,
     0.031082153,  0.031478882,  0.031738281,  0.031845093,
     0.031814575,  0.031661987,  0.031387329,  0.031005859,
     0.030532837,  0.029937744,  0.029281616,  0.028533936,
     0.027725220,  0.026840210,  0.025909424,  0.024932861,
     0.023910522,  0.022857666,  0.021789551,  0.020690918,
     0.019577026,  0.018463135,  0.017349243,  0.016235352,
     0.015121460,  0.014022827,  0.012939453,  0.011886597,
     0.010848999,  0.009841919,  0.008865356,  0.007919312,
     0.007003784,  0.006118774,  0.005294800,  0.004486084,
     0.003723145,  0.003005981,  0.002334595,  0.001693726,
     0.001098633,  0.000549316,  0.000030518, -0.000442505,
    -0.000869751, -0.001266479, -0.001617432, -0.001937866,
    -0.002227783, -0.002487183, -0.002700806, -0.002883911,
    -0.003051758, -0.003173828, -0.003280640, -0.003372192,
    -0.003417969, -0.003463745, -0.003479004, -0.003479004,
    -0.003463745, -0.003433228, -0.003387451, -0.003326416,
     0.003250122,  0.003173828,  0.003082275,  0.002990723,
     0.002899170,  0.002792358,  0.002685547,  0.002578735,
     0.002456665,  0.002349854,  0.002243042,  0.002120972,
     0.002014160,  0.001907349,  0.001785278,  0.001693726,
     0.001586914,  0.001480103,  0.001388550,  0.001296997,
     0.001205444,  0.001113892,  0.001037598,  0.000961304,
     0.000885010,  0.000808716,  0.000747681,  0.000686646,
     0.000625610,  0.000579834,  0.000534058,  0.000473022,
     0.000442505,  0.000396729,  0.000366211,  0.000320435,
     0.000289917,  0.000259399,  0.000244141,  0.000213623,
     0.000198364,  0.000167847,  0.000152588,  0.000137329,
     0.000122070,  0.000106812,  0.000106812,  0.000091553,
     0.000076294,  0.000076294,  0.000061035,  0.000061035,
     0.000045776,  0.000045776,  0.000030518,  0.000030518,
     0.000030518,  0.000030518,  0.000015259,  0.000015259,
     0.000015259,  0.000015259,  0.000015259,  0.000015259,
];

/// Pair PCM positions i and 32-i for i in 1..16 by reversing positions
/// 17..32 of each 32-coefficient row. This puts the second coefficient
/// at 16+i, exactly 16 places after its partner. The linked decoder needs
/// only this permutation of D, with the same 512 coefficients.
static WINDOW: [f32; 512] = {
    let mut table = SYNTHESIS_D;
    let mut row = 0;
    while row < 512 {
        let mut i = 1;
        while i < 16 {
            table[row + 16 + i] = SYNTHESIS_D[row + 32 - i];
            i += 1;
        }
        row += 32;
    }
    table
};

/// The last 16 DCTs for one channel, newest first from the current write slot.
/// A row holds the 32 independent values of a 64-sample synthesis vector.
pub struct SynthesisState {
    history: [[f32; 32]; 16],
    front: usize,
}

impl SynthesisState {
    pub const fn new() -> Self {
        Self {
            history: [[0.0; 32]; 16],
            front: 0,
        }
    }

    pub fn reset(&mut self) {
        self.history.fill([0.0; 32]);
        self.front = 0;
    }
}

/// Convert 18 time slots of 32 subbands into 18 blocks of 32 PCM samples.
///
/// ISO/IEC 11172-3, Figures A.2-A.4, forms a 64-element vector V from
/// each slot. Following K. Konstantinides, [Fast subband filtering in MPEG
/// audio coding](https://ieeexplore.ieee.org/document/300309), compute
/// it from a 32-point DCT of the subband samples `x[s]`.
///
/// Define `C[k]` as the sum of `x[s] * cos(k * (2s + 1) * pi / 64)`
/// over all subbands. The standard needs `V[i] = C[16+i]`. At `k = 32`
/// every angle is an odd multiple of pi/2, so `C[32] = 0`. At `64 +/- k`,
/// adding an odd multiple of pi flips the sign and cosine is even, so
/// `C[64 +/- k] = -C[k]`. Thus `C[0..32]` suffices even for `V[63]`.
pub fn synthesis(state: &mut SynthesisState, in_samples: &[f32; 576], out: &mut [f32]) {
    let mut subbands = [0.0; 32];

    for b in 0..18 {
        // Each subband spans 18 consecutive samples. Transform one time
        // slice directly into the slot that held the oldest DCT.
        for i in 0..32 {
            subbands[i] = in_samples[18 * i + b];
        }
        dct2_32(&subbands, &mut state.history[state.front]);

        // For each pair of ages 2j and 2j+1, apply the next 64 window
        // coefficients to the first half of the even V and the second
        // half of the odd V. Accumulate in age order to keep f32 rounding.
        let pcm = &mut out[b * 32..b * 32 + 32];
        pcm.fill(0.0);
        let mut center = 0.0;
        for j in 0..8 {
            let age = state.front + 2 * j;
            let even = &state.history[age & 15];
            let odd = &state.history[(age + 1) & 15];
            let k = 64 * j;

            // Position 16 uses C[32] = 0 and C[64] = -C[0].
            // Keep it separate so the loop can cover 16 contiguous
            // lanes even though position 0 has no mirror in the block.
            center -= odd[0] * WINDOW[k + 48];

            // Positions i and 32-i share two DCT values. The even row
            // uses C[16+i] and C[48-i] = -C[16+i]. Both odd positions
            // use C[64 +/- (16-i)] = -C[16-i].
            for i in 0..16 {
                let a = even[16 + i];
                let b = odd[16 - i];
                pcm[i] += a * WINDOW[k + i];
                pcm[i] -= b * WINDOW[k + 32 + i];
                pcm[16 + i] -= a * WINDOW[k + 16 + i];
                pcm[16 + i] -= b * WINDOW[k + 48 + i];
            }
        }

        // Replace the unused mirror of position 0 and undo the window
        // permutation once after all 16 rows have contributed.
        pcm[16] = center;
        pcm[17..].reverse();

        // Moving back one slot makes this row age one on the next pass.
        state.front = (state.front + 15) & 15;
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "DCT indices fit five bits and reference coefficients are rounded to binary32."
)]
mod tests {
    use super::{SYNTHESIS_D, SynthesisState, dct2_32, synthesis};
    use core::f64;

    #[test]
    fn folded_history_matches_expanded_vectors() {
        // Feed consecutive granules across multiple wraps. Keep all 64
        // entries of V in the reference and shift them in physical order.
        let mut state = SynthesisState::new();
        let mut vectors = [[0.0; 64]; 16];
        for granule in 0..3 {
            let input = core::array::from_fn(|i| {
                let n = granule * 576 + i;
                ((n * 137 % 509) as f32 - 254.0) / 256.0
            });
            let mut pcm = [f32::NAN; 576];
            synthesis(&mut state, &input, &mut pcm);

            for slot in 0..18 {
                let x = core::array::from_fn(|s| input[18 * s + slot]);
                let mut c = [0.0; 32];
                dct2_32(&x, &mut c);
                vectors.rotate_right(1);
                vectors[0] = core::array::from_fn(|i| match i {
                    0..16 => c[16 + i],
                    16 => 0.0,
                    17..48 => -c[48 - i],
                    _ => -c[i - 48],
                });

                // Use the first half of V at even ages and the second
                // half at odd ages, adding one term at a time per sample.
                for i in 0..32 {
                    let mut expected = 0.0_f32;
                    for (age, v) in vectors.iter().enumerate() {
                        expected += v[(age % 2) * 32 + i] * SYNTHESIS_D[age * 32 + i];
                    }
                    assert_eq!(pcm[slot * 32 + i].to_bits(), expected.to_bits());
                }
            }
        }

        state.reset();
        let mut pcm = [f32::NAN; 576];
        synthesis(&mut state, &[0.0; 576], &mut pcm);
        assert_eq!(pcm, [0.0; 576]);
    }

    fn dct2_32_analytical(x: &[f32; 32]) -> [f32; 32] {
        const PI_32: f64 = f64::consts::PI / 32.0;

        let mut result = [0f32; 32];
        for (i, item) in result.iter_mut().enumerate() {
            *item = x
                .iter()
                .enumerate()
                .map(|(j, &jtem)| jtem * (PI_32 * (i as f64) * ((j as f64) + 0.5)).cos() as f32)
                .sum();
        }

        result
    }

    #[test]
    fn verify_dct2_32() {
        const TEST_VECTOR: [f32; 32] = [
            0.1710, 0.1705, 0.3476, 0.1866, 0.4784, 0.6525, 0.2690, 0.9996, //
            0.1864, 0.7277, 0.1163, 0.6620, 0.0911, 0.3225, 0.1126, 0.5344, //
            0.7839, 0.9741, 0.8757, 0.5763, 0.5926, 0.2756, 0.1757, 0.6531, //
            0.7101, 0.7376, 0.1924, 0.0351, 0.8044, 0.2409, 0.9347, 0.9417, //
        ];

        let mut test_result = [0f32; 32];
        dct2_32(&TEST_VECTOR, &mut test_result);

        let actual_result = dct2_32_analytical(&TEST_VECTOR);
        for i in 0..32 {
            assert!((actual_result[i] - test_result[i]).abs() < 0.00001);
        }
    }
}
