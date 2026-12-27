//! Prove storage and angular grid bounds separately from twiddle generation.

use super::{TransformError, fft_storage, period};

#[kani::proof]
fn dct_fft_workspace() {
    let m: usize = kani::any();
    let inner: usize = kani::any();

    // A pair needs eight bytes. The limit applies to the entire slice,
    // including temporary complex values from the borrowed FFT.
    let max_pairs = isize::MAX as usize / 8;
    let result = fft_storage::<f32>(m, inner);
    if m == 0 {
        assert!(result == Err(TransformError::InvalidLength));
    } else if m <= max_pairs && inner <= max_pairs - m {
        assert!(result == Ok(2 * m + 2 * inner));
    } else {
        assert!(result == Err(TransformError::SizeOverflow));
    }
    kani::cover!(m == max_pairs && inner == 0, "largest workspace");
    kani::cover!(m == 1 && inner == usize::MAX, "sum overflows");
}

#[kani::proof]
fn dct_rotation_periods() {
    let m: usize = kani::any();
    // DCT-II, recursive type II/IV, and borrowed type IV respectively.
    let factor = match kani::any::<u8>() {
        0 => 4,
        1 => 16,
        _ => 32,
    };
    let result = period(m, factor);
    if m <= usize::MAX / factor {
        assert!(result == Ok(m * factor));
        if m > 0 && factor == 32 {
            let j: usize = kani::any();
            if j < m {
                assert!(((j << 3) | 1) == 8 * j + 1);
                assert!(8 * j + 1 < m * factor);
            }
        }
    } else {
        assert!(result == Err(TransformError::SizeOverflow));
    }
    kani::cover!(factor == 32 && result.is_err(), "borrowed period overflows");
}
