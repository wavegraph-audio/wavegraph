//! Fixed-size butterflies and planned reductions to smaller transforms.

pub mod type2and3_butterflies;

#[cfg(feature = "alloc")]
mod type1_convert_to_fft;
#[cfg(feature = "alloc")]
mod type2and3_convert_to_fft;
#[cfg(feature = "alloc")]
mod type2and3_splitradix;
#[cfg(feature = "alloc")]
mod type4_convert_to_fft;
#[cfg(feature = "alloc")]
mod type4_convert_to_type3;
#[cfg(feature = "alloc")]
mod type6and7_convert_to_fft;

#[cfg(feature = "alloc")]
pub use self::{
    type1_convert_to_fft::{Dct1ConvertToFft, Dst1ConvertToFft},
    type2and3_convert_to_fft::Type2And3ConvertToFft,
    type2and3_splitradix::Type2And3SplitRadix,
    type4_convert_to_fft::Type4ConvertToFftOdd,
    type4_convert_to_type3::Type4ConvertToType3Even,
    type6and7_convert_to_fft::Dst6And7ConvertToFft,
};
