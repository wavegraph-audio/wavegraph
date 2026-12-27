//! Bounds for an arbitrary stage and exact results for small blocks.
//! The bounds depend only on the plan, regardless of the sample bits.

use super::{Complex, FftDirection, Radix2, Radix2Error, TwiddleTable, reverse_index, stage};

#[kani::proof]
fn bit_reversal_is_a_permutation() {
    let bits: u32 = kani::any();
    kani::assume(bits > 0 && bits < usize::BITS);
    let n = 1usize << bits;
    let i: usize = kani::any();
    kani::assume(i < n);

    // Each partner is in range and points back to i. Taking only i < j
    // in the kernel therefore swaps each distinct pair exactly once.
    let j = reverse_index(i, bits);
    assert!(j < n && reverse_index(j, bits) == i);

    // The identity is also an involution. Check the source of each bit
    // to pin down the order of the even and odd subtransforms.
    let bit: u32 = kani::any();
    kani::assume(bit < bits);
    let source = bits - 1 - bit;
    assert!(((j >> bit) & 1) == ((i >> source) & 1));
    kani::cover!(bits == usize::BITS - 1 && i < j, "widest swap");
}

#[kani::proof]
fn stage_partitions_block_and_root_grid() {
    let bits: u32 = kani::any();
    let grid_bits: u32 = kani::any();
    let s: u32 = kani::any();
    kani::assume(s < bits && bits < usize::BITS);
    kani::assume(grid_bits < usize::BITS && bits <= grid_bits + 1);
    let n = 1usize << bits;
    let roots = 1usize << grid_bits;

    // A nonempty group partitions the whole block. Reconstructing H
    // from the stride rules out a truncated step on a larger grid.
    let (m, stride) = stage(roots, s);
    assert!(m == 1usize << (s + 1) && m <= n);
    assert!(n & (m - 1) == 0);
    assert!(stride > 0 && stride << s == roots);

    // Check the actual product with overflow checks enabled. The last
    // lookup must end exactly one stride before the missing half-turn.
    let k: usize = kani::any();
    kani::assume(k < m / 2);
    let index = k * stride;
    assert!(index < roots);
    if k + 1 == m / 2 {
        assert!(index + stride == roots);
        kani::cover!(n == 128 && roots == 1024 && m == n, "shared grid");
    }
}

static TABLE: TwiddleTable<f32, 4> = TwiddleTable::<f32, 4>::new();

#[kani::proof]
fn borrowed_plan_checks_length_and_stride() {
    // A four-root grid can serve 1, 2, 4, or 8 points. Ask the public
    // constructor for any machine length, including malformed requests.
    let n: usize = kani::any();
    let plan = Radix2::from_table(n, FftDirection::Forward, &TABLE);
    if !n.is_power_of_two() {
        assert!(matches!(plan, Err(Radix2Error::InvalidLength)));
        return;
    }
    if n > 8 {
        assert!(matches!(plan, Err(Radix2Error::TableTooShort)));
        return;
    }

    // Real transforms use this final stride to separate the packed
    // spectra. One full period on the shared grid spans eight steps.
    let plan = plan.expect("valid plan");
    assert!(plan.len == n);
    if n >= 2 {
        let (roots, stride) = plan.final_roots();
        assert!(roots.len() == 4 && n * stride == 8);
        kani::cover!(n == 2, "widest stride");
    }
}

#[kani::proof]
#[kani::unwind(3)]
fn singleton_preserves_bits() {
    // No arithmetic may quiet a signaling NaN or change a zero's sign.
    let plan = Radix2::from_table(1, FftDirection::Forward, &TABLE).expect("singleton");
    let [re, im]: [u32; 2] = kani::any();
    let mut x = [Complex::new(f32::from_bits(re), f32::from_bits(im))];
    plan.process(&mut x).expect("valid transform dimensions");
    assert!(x[0].re.to_bits() == re && x[0].im.to_bits() == im);
    kani::cover!(re == 0x8000_0000 && im == 0x7f80_0001, "zero and NaN");
}

#[kani::proof]
#[kani::unwind(6)]
fn four_points_match_fourier_sum() {
    // Every fourth root is an exact quarter turn. Widen first so any
    // four signed 16-bit lanes can add or subtract without overflow.
    let lanes: [[i16; 2]; 4] = kani::any();
    let mut block = lanes.map(|[re, im]| Complex::new(i32::from(re), i32::from(im)));
    let [a, b, c, d] = block;

    // Exercise both signs in the production kernel. Only the scalar
    // type changes. The public API still requires floating point.
    let inverse: bool = kani::any();
    let plan = Radix2 {
        len: 4,
        roots: &[Complex::new(1, 0), Complex::new(0, -1)],
        direction: if inverse {
            FftDirection::Inverse
        } else {
            FftDirection::Forward
        },
    };
    plan.transform(&mut block);

    // Expand X[k] = sum_j x[j] W^(j*k) in input order. W is -i for
    // analysis and +i for synthesis, W^2 = -1, and W^3 = -W.
    let turn = |z: Complex<i32>| {
        if inverse {
            Complex::new(-z.im, z.re)
        } else {
            Complex::new(z.im, -z.re)
        }
    };
    assert!(block[0] == a + b + c + d);
    assert!(block[1] == a + turn(b) - c - turn(d));
    assert!(block[2] == a - b + c - d);
    assert!(block[3] == a - turn(b) - c + turn(d));
    kani::cover!(inverse && a.re == i32::from(i16::MIN), "inverse");
}
