mod bluesteins_algorithm;
mod dft;
mod good_thomas_algorithm;
mod mixed_radix;
mod raders_algorithm;
mod radix3;
mod radix4;
mod radixn;
pub(crate) mod scalar_column_butterflies;
mod scalar_vector;

/// FFT algorithms specialized for fixed sizes.
pub mod butterflies;

pub use self::bluesteins_algorithm::BluesteinsAlgorithm;
pub use self::dft::Dft;
pub use self::good_thomas_algorithm::{GoodThomasAlgorithm, GoodThomasAlgorithmSmall};
pub use self::mixed_radix::{MixedRadix, MixedRadixSmall};
pub use self::raders_algorithm::RadersAlgorithm;
pub use self::radix3::Radix3;
pub use self::radix4::Radix4;
pub(crate) use self::radixn::RadixN;

// The length and direction identify the transform without dumping tables of
// coefficients or requiring every inner FFT in a composite plan to be Debug.
macro_rules! debug_fft {
    ($($algorithm:ident),+ $(,)?) => {
        $(
            impl<T: crate::FftNum> core::fmt::Debug for $algorithm<T> {
                fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                    f.debug_struct(stringify!($algorithm))
                        .field("len", &crate::Length::len(self))
                        .field("direction", &crate::Direction::fft_direction(self))
                        .finish_non_exhaustive()
                }
            }
        )+
    };
}

debug_fft!(
    BluesteinsAlgorithm,
    Dft,
    GoodThomasAlgorithm,
    GoodThomasAlgorithmSmall,
    MixedRadix,
    MixedRadixSmall,
    RadersAlgorithm,
    Radix3,
    Radix4,
);

// Mixed-radix and Good-Thomas transforms use the same scratch layout.
// The order of their two passes differs, so callers supply the inner
// transforms in execution order.
struct ScratchLengths {
    inplace: usize,
    outofplace: usize,
    immutable: usize,
}

impl ScratchLengths {
    fn for_passes<T: crate::FftNum>(
        len: usize,
        first: &dyn crate::Fft<T>,
        second: &dyn crate::Fft<T>,
    ) -> Self {
        let first_inplace = first.get_inplace_scratch_len();
        let second_inplace = second.get_inplace_scratch_len();

        // Either pass can reuse an idle data buffer if its scratch fits.
        // A larger request needs a separate, contiguous slice.
        let external = |needed| if needed > len { needed } else { 0 };
        let with_buffer = |needed| {
            len.checked_add(needed)
                .expect("FFT scratch length overflow")
        };

        // Within one data buffer, reserve a second buffer for the transpose.
        // The first pass can reuse the original buffer. The second writes
        // out of place, so both buffers are occupied during that pass.
        let inplace = with_buffer(external(first_inplace).max(second.get_outofplace_scratch_len()));

        // With two writable buffers, each pass can borrow the idle one.
        let outofplace = external(first_inplace.max(second_inplace));

        // With read-only input, the first pass has all the scratch to itself.
        // The second must share it with the transposed data.
        let immutable = first_inplace.max(with_buffer(second_inplace));

        Self {
            inplace,
            outofplace,
            immutable,
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;

    use super::{GoodThomasAlgorithm, GoodThomasAlgorithmSmall, MixedRadix};
    use crate::{Fft, FftDirection, test_utils::BigScratchAlgorithm};

    // Report arbitrary dimensions without allocating buffers of those sizes.
    fn inner(len: usize, inplace_scratch: usize) -> Arc<dyn Fft<f32>> {
        Arc::new(BigScratchAlgorithm {
            len,
            inplace_scratch,
            outofplace_scratch: 0,
            immut_scratch: 0,
            direction: FftDirection::Forward,
        })
    }

    #[test]
    #[should_panic(expected = "GoodThomasAlgorithm length overflow")]
    fn good_thomas_rejects_length_overflow() {
        GoodThomasAlgorithm::new(inner(2, 0), inner(usize::MAX, 0));
    }

    #[test]
    #[should_panic(expected = "MixedRadix length overflow")]
    fn mixed_radix_rejects_length_overflow() {
        MixedRadix::new(inner(2, 0), inner(usize::MAX, 0));
    }

    #[test]
    #[should_panic(expected = "Good-Thomas index table overflow")]
    fn good_thomas_checks_both_index_tables_fit() {
        GoodThomasAlgorithmSmall::new(inner(1, 0), inner(usize::MAX, 0));
    }

    #[test]
    #[should_panic(expected = "FFT scratch length overflow")]
    fn in_place_scratch_includes_the_first_pass() {
        GoodThomasAlgorithm::new(inner(2, usize::MAX), inner(3, 0));
    }

    #[test]
    #[should_panic(expected = "FFT scratch length overflow")]
    fn immutable_scratch_includes_the_second_pass() {
        MixedRadix::new(inner(2, usize::MAX), inner(3, 0));
    }
}
