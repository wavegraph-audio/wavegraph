pub(crate) mod prime;
mod radix2;
pub use radix2::{Radix2, Radix2Error};

#[cfg(feature = "alloc")]
mod bluesteins_algorithm;
#[cfg(feature = "alloc")]
mod dft;
#[cfg(feature = "alloc")]
mod good_thomas_algorithm;
#[cfg(feature = "alloc")]
mod mixed_radix;
#[cfg(feature = "alloc")]
mod raders_algorithm;
#[cfg(feature = "alloc")]
mod radix3;
#[cfg(feature = "alloc")]
mod radix4;
#[cfg(feature = "alloc")]
mod radixn;
#[cfg(feature = "alloc")]
pub(crate) mod scalar_column_butterflies;
#[cfg(feature = "alloc")]
mod scalar_vector;

/// FFT algorithms specialized for fixed sizes.
pub mod butterflies;

#[cfg(feature = "alloc")]
pub(crate) use self::radixn::RadixN;
#[cfg(feature = "alloc")]
pub use self::{
    bluesteins_algorithm::BluesteinsAlgorithm,
    dft::Dft,
    good_thomas_algorithm::{GoodThomasAlgorithm, GoodThomasAlgorithmSmall},
    mixed_radix::{MixedRadix, MixedRadixSmall},
    raders_algorithm::RadersAlgorithm,
    radix3::Radix3,
    radix4::Radix4,
};

// The length and direction identify the transform without dumping tables of
// coefficients or requiring every inner FFT in a composite plan to be Debug.
#[cfg(feature = "alloc")]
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

#[cfg(feature = "alloc")]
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
#[cfg(feature = "alloc")]
struct ScratchLengths {
    inplace: usize,
    outofplace: usize,
    immutable: usize,
}

#[cfg(feature = "alloc")]
impl ScratchLengths {
    fn for_passes<T: crate::FftNum>(
        len: usize,
        first: &dyn crate::Fft<T>,
        second: &dyn crate::Fft<T>,
    ) -> Result<Self, crate::TransformError> {
        let first_inplace = first.get_inplace_scratch_len();
        let second_inplace = second.get_inplace_scratch_len();

        // Either pass can reuse an idle data buffer if its scratch fits.
        // A larger request needs a separate, contiguous slice.
        let external = |needed| if needed > len { needed } else { 0 };
        let with_buffer = |needed| {
            len.checked_add(needed)
                .ok_or(crate::TransformError::SizeOverflow)
        };

        // Within one data buffer, reserve a second buffer for the transpose.
        // The first pass can reuse the original buffer. The second writes
        // out of place, so both buffers are occupied during that pass.
        let inplace =
            with_buffer(external(first_inplace).max(second.get_outofplace_scratch_len()))?;

        // With two writable buffers, each pass can borrow the idle one.
        let outofplace = external(first_inplace.max(second_inplace));

        // With read-only input, the first pass has all the scratch to itself.
        // The second must share it with the transposed data.
        let immutable = first_inplace.max(with_buffer(second_inplace)?);

        for count in [inplace, outofplace, immutable] {
            core::alloc::Layout::array::<num_complex::Complex<T>>(count)
                .map_err(|_| crate::TransformError::SizeOverflow)?;
        }
        Ok(Self {
            inplace,
            outofplace,
            immutable,
        })
    }
}

#[cfg(all(test, feature = "alloc"))]
mod tests {
    use alloc::sync::Arc;

    use super::{GoodThomasAlgorithm, GoodThomasAlgorithmSmall, MixedRadix};
    use crate::{Fft, FftDirection, test_utils::BigScratchAlgorithm};

    // Report arbitrary dimensions without allocating buffers of those sizes.
    fn inner(len: usize, inplace_scratch: usize) -> Arc<dyn Fft<f32> + Send + Sync> {
        Arc::new(BigScratchAlgorithm {
            len,
            inplace_scratch,
            outofplace_scratch: 0,
            immut_scratch: 0,
            direction: FftDirection::Forward,
        })
    }

    #[test]
    fn good_thomas_rejects_length_overflow() {
        assert!(matches!(
            GoodThomasAlgorithm::new(inner(2, 0), inner(usize::MAX, 0)),
            Err(crate::TransformError::SizeOverflow)
        ));
    }

    #[test]
    fn mixed_radix_rejects_length_overflow() {
        assert!(matches!(
            MixedRadix::new(inner(2, 0), inner(usize::MAX, 0)),
            Err(crate::TransformError::SizeOverflow)
        ));
    }

    #[test]
    fn good_thomas_checks_both_index_tables_fit() {
        assert!(matches!(
            GoodThomasAlgorithmSmall::new(inner(1, 0), inner(usize::MAX, 0)),
            Err(crate::TransformError::SizeOverflow)
        ));
    }

    #[test]
    fn in_place_scratch_includes_the_first_pass() {
        assert!(matches!(
            GoodThomasAlgorithm::new(inner(2, usize::MAX), inner(3, 0)),
            Err(crate::TransformError::SizeOverflow)
        ));
    }

    #[test]
    fn immutable_scratch_includes_the_second_pass() {
        assert!(matches!(
            MixedRadix::new(inner(2, usize::MAX), inner(3, 0)),
            Err(crate::TransformError::SizeOverflow)
        ));
    }
}
