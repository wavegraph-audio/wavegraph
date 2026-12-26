//! Discrete sine transforms (DST) for real samples.
//!
//! An odd reflection replaces the even reflection of a cosine transform.
//! For instance, DST-II projects onto
//! `sin(pi (j + 1/2) (k + 1) / N)`. Alternating the signs of the input
//! and reversing the output converts DCT-II into DST-II. Both operations
//! therefore share a [type II/III plan](crate::dct::TransformType2And3).
//! See [`crate::dct`] for the normalization of each inverse pair.

#[cfg(feature = "alloc")]
pub use crate::dct::DctPlanner;
pub use crate::dct::{Dst1, Dst2, Dst3, Dst4, Dst5, Dst6, Dst6And7, Dst7, Dst8};
