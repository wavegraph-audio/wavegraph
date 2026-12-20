//! PCM and normalized floating-point samples for WaveGraph.
//!
//! [`FromSample`] and [`Sample::to_sample`] preserve signal level. Integer
//! conversions align the most significant bits. Floats use -1.0 to +1.0,
//! with +1.0 clipped to the largest positive integer. For floats already
//! in PCM units, use [`pcm16_from_f32`] or [`I24::from_pcm_f32`] instead.
//!
//! ```
//! use wavegraph_core::sample::{FromSample, I24, Sample};
//!
//! let half = I24::from_sample(0.5_f32);
//! assert_eq!(half.inner(), 1 << 22);
//! assert_eq!(half.to_sample::<i16>(), 1 << 14);
//! assert_eq!(I24::from_pcm_f32(0.5), I24::SILENCE);
//! ```
//!
//! For an accumulator already in 24-bit units, clip once at the output with
//! [`I24::from_pcm_i32`]. For a full-scale 32-bit source, [`FromSample`]
//! aligns the sign bits by discarding the low eight bits.
//!
//! ```
//! use wavegraph_core::sample::{FromSample, I24};
//!
//! assert_eq!(I24::from_pcm_i32(256).inner(), 256);
//! assert_eq!(I24::from_sample(256_i32).inner(), 1);
//! assert_eq!(I24::from_pcm_f32(-1.75).inner(), -1);
//! ```
//!
//! The FM-1 audio driver consumes signed Q23 words. Use [`I24::as_i32_slice`]
//! to borrow them directly. Converting to full-scale `i32` would multiply
//! each sample by 256.
//!
//! This module adapts the conversions from `wavegraph-sample` 0.2. The
//! original 0.1 crate forked [RustAudio's `dasp_sample`][source] by
//! mitchmindtree. Version 0.2 narrowed the set of formats and revised
//! the conversion traits, clipping, and access to PCM words.
//!
//! [source]: https://github.com/RustAudio/dasp/tree/d0892971a3b72dee9b3ff0d16f94b0962605e858/dasp_sample

mod conv;
mod pcm;

pub use conv::{FromSample, Sample};
pub use pcm::{I24, pcm16_from_f32};
