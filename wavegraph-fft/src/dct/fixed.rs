//! Fixed-size f32 cosine kernels for short blocks and synthesis banks.
//! The input and output arrays are distinct. The scaling is the same as
//! [the other cosine transforms](super), without an orthonormal DC factor.
//! These sizes require neither a planner nor writable coefficient tables.

#![forbid(unsafe_code)]
#![allow(
    clippy::arithmetic_side_effects,
    reason = "The fixed array lengths bound all indices. Samples use floating-point arithmetic."
)]

/// Six-point DCT-IV in natural bin order.
///
/// For six inputs the angle is (2j+1)(2k+1) pi/24. Reduce each
/// odd numerator modulo 48 and reflect at 12 and 24. Only the
/// first six odd cosines survive, rounded once to binary32.
#[inline]
pub fn dct4_6(input: &[f32; 6], output: &mut [f32; 6]) {
    const A: f32 = 0.991_444_9;
    const B: f32 = 0.923_879_5;
    const C: f32 = 0.793_353_3;
    const D: f32 = 0.608_761_4;
    const E: f32 = 0.382_683_43;
    const F: f32 = 0.130_526_19;

    // Accumulate the negative basis and restore the sign once. This
    // preserves the rounding and signed zeros of a folded inverse
    // whose middle six samples are the negated, reversed DCT-IV.
    const NEGATIVE: [[f32; 6]; 6] = [
        [-A, -B, -C, -D, -E, -F],
        [-B, -E, E, B, B, E],
        [-C, E, A, F, -B, -D],
        [-D, B, F, -A, E, C],
        [-E, B, -B, E, E, -B],
        [-F, E, -D, C, -B, A],
    ];
    for (bin, row) in output.iter_mut().zip(&NEGATIVE) {
        let first = input[0] * row[0] + input[1] * row[1];
        let middle = first + input[2] * row[2] + input[3] * row[3];
        *bin = -(middle + input[4] * row[4] + input[5] * row[5]);
    }
}

/// Eighteen-point DCT-IV using two scaled nine-point DCT-IIs.
///
/// For angle t = (j+1/2) pi/18, the product
/// `2 cos(t/2) cos(kt) = cos((k-1/2)t) + cos((k+1/2)t)`
/// gives the sum of neighboring DCT-IV bins. Subtraction recovers
/// one new bin at a time. See S.-W. Lee, [Improved algorithm for
/// efficient computation of the forward and backward MDCT in MPEG
/// audio coder](https://ieeexplore.ieee.org/document/974789),
/// equations (16) and (23).
pub fn dct4_18(input: &[f32; 18], output: &mut [f32; 18]) {
    // The two sets of gains are 2 cos(t/2) and 2 cos(t). Precompute
    // in double precision and round each multiplier to f32 once.
    const HALF_ANGLE: [f32; 18] = [
        1.998_096_5,
        1.982_889_8,
        1.952_592,
        1.907_433_9,
        1.847_759,
        1.774_021_6,
        1.686_782_8,
        1.586_706_6,
        1.474_554_7,
        1.351_180_4,
        1.217_522_9,
        1.074_599_3,
        0.923_497_2,
        0.765_366_85,
        0.601_411_6,
        0.432_879_24,
        0.261_052_37,
        0.087_238_77,
    ];
    const ANGLE: [f32; 9] = [
        1.992_389_4,
        1.931_851_6,
        1.812_615_6,
        1.638_304_1,
        core::f32::consts::SQRT_2,
        1.147_152_9,
        0.845_236_54,
        0.517_638_1,
        0.174_311_49,
    ];

    // Reflection sends t to pi-t. Even frequencies therefore use
    // sums. Multiplying differences by 2 cos(t) gives the sum of
    // the two neighboring odd frequencies at each even frequency.
    let mut sums = [0.0; 9];
    let mut differences = [0.0; 9];
    for j in 0..9 {
        let left = input[j] * HALF_ANGLE[j];
        let right = input[17 - j] * HALF_ANGLE[17 - j];
        sums[j] = left + right;
        differences[j] = (left - right) * ANGLE[j];
    }
    let even = scaled_nine(sums);
    let odd = scaled_nine(differences);

    // scaled_nine doubles non-DC bins. At odd index 1 the reflected
    // neighbor is itself, so odd[0] already gives twice that bin.
    // Undo the odd-bin recurrence first, then the half-angle recurrence.
    let mut prior_odd = odd[0];
    output[0] = 0.5 * even[0];
    output[1] = 0.5 * prior_odd - output[0];
    for k in 1..9 {
        prior_odd = odd[k] - prior_odd;
        output[2 * k] = 0.5 * even[k] - output[2 * k - 1];
        output[2 * k + 1] = 0.5 * prior_odd - output[2 * k];
    }
}

// Return the DC sum followed by twice each remaining DCT-II bin.
// The mirrored pairs are centered at j=4. For even k=2r the weights
// are (-1)^r cos(2r(4-j) pi/9). Odd k gives sine weights instead.
#[inline]
fn scaled_nine(x: [f32; 9]) -> [f32; 9] {
    // Pair the terms at pi/3 +/- pi/9. Their cosines sum to
    // 2 cos(pi/3) cos(pi/9) = cos(pi/9). Grouping the resulting
    // differences lets each doubled cosine product serve two bins.
    let outer = x[0] + x[8];
    let third = x[1] + x[7];
    let middle = x[2] + x[6];
    let inner = x[3] + x[5];
    let sides = (inner + middle) + outer;
    let center = x[4] + third;
    let base = 2.0 * x[4] - third;
    let c1 = 1.879_385_2 * (middle - outer);
    let c2 = -1.532_088_9 * (inner - middle);
    let c4 = -0.347_296_36 * (inner - outer);

    // Subtracting the sines at those angles gives sin(pi/9).
    // Alternate the pair directions to absorb signs and preserve
    // the order of the subtractions for signed zero.
    // The remaining fixed weight is 2 sin(pi/3) = sqrt(3).
    let one = x[3] - x[5];
    let two = x[6] - x[2];
    let three = x[1] - x[7];
    let four = x[8] - x[0];
    let s1 = -0.684_040_3 * (two + four);
    let s2 = -1.285_575_3 * (one + two);
    let s4 = -1.969_615_5 * (one - four);
    let common = -1.732_050_8 * three;
    let third_bin = -1.732_050_8 * ((one - two) + four);

    [
        center + sides,
        s2 - (common + s4),
        c2 - (base + c1),
        third_bin,
        (base - c1) - c4,
        (common - s1) - s4,
        sides - 2.0 * center,
        (common + s1) + s2,
        (base + c4) + c2,
    ]
}

// At length N, Lee's odd branch multiplies a reflected difference
// by 1/(2 cos((2j+1) pi/(2N))). All five stages lie on a 128-point
// FFT grid. Divide in f64 at compile time before rounding the gain.
#[allow(
    clippy::cast_possible_truncation,
    reason = "The final weights are stored at the precision of the samples."
)]
const fn weight(n: usize, j: usize) -> f32 {
    const GRID: crate::TwiddleTable<f64, 64> = crate::TwiddleTable::<f64, 64>::new();
    let index = (2 * j + 1) * (32 / n);
    (0.5 / GRID.as_slice()[index].re) as f32
}

#[inline(always)]
fn pair([a, b]: [f32; 2]) -> [f32; 2] {
    [a + b, (a - b) * core::f32::consts::FRAC_1_SQRT_2]
}

// Expand the split at each fixed size so every angle and index is
// constant even in size-optimized builds. With t=(j+1/2) pi/N,
// cos(2kt) + cos((2k+2)t) = 2 cos(t) cos((2k+1)t). The weighted
// branch therefore yields an odd bin by summing adjacent results.
// At the last bin cos(Nt) vanishes and only one term remains.
macro_rules! split {
    ($x:ident, $n:literal, $half:ident, $($j:literal),+) => {{
        let even = $half([$($x[$j] + $x[$n - 1 - $j]),+]);
        let odd = $half([$(
            ($x[$j] - $x[$n - 1 - $j]) * const { weight($n, $j) }
        ),+]);
        let mut result = [0.0; $n];
        for k in 0..($n / 2 - 1) {
            result[2 * k] = even[k];
            result[2 * k + 1] = odd[k] + odd[k + 1];
        }
        result[$n - 2] = even[$n / 2 - 1];
        result[$n - 1] = odd[$n / 2 - 1];
        result
    }};
}

#[inline(always)]
fn four(x: [f32; 4]) -> [f32; 4] {
    split!(x, 4, pair, 0, 1)
}

#[inline(always)]
fn eight(x: [f32; 8]) -> [f32; 8] {
    split!(x, 8, four, 0, 1, 2, 3)
}

#[inline(always)]
fn sixteen(x: [f32; 16]) -> [f32; 16] {
    split!(x, 16, eight, 0, 1, 2, 3, 4, 5, 6, 7)
}

/// Thirty-two-point DCT-II with unit DC weight. The even branch
/// recursively transforms reflected sums, and the odd branch
/// transforms scaled differences. See B. G. Lee, [A new algorithm
/// to compute the discrete cosine transform](https://ieeexplore.ieee.org/document/1164443),
/// IEEE Transactions on ASSP 32(6), 1984, pp. 1243-1245.
pub fn dct2_32(x: &[f32; 32], output: &mut [f32; 32]) {
    *output = split!(
        x, 32, sixteen, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15
    );
}
