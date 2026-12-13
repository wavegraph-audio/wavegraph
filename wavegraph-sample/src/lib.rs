//! PCM and normalized floating-point samples for WaveGraph.
//!
//! [`FromSample`] and [`Sample::to_sample`] preserve signal level. Integer
//! conversions align the most significant bits. Floats use -1.0 to +1.0,
//! with +1.0 clipped to the largest positive integer. For floats already
//! in PCM units, use [`pcm16_from_f32`] or [`I24::from_pcm_f32`] instead.
//!
//! ```
//! use wavegraph_sample::{FromSample, I24, Sample};
//!
//! let half = I24::from_sample(0.5_f32);
//! assert_eq!(half.inner(), 1 << 22);
//! assert_eq!(half.to_sample::<i16>(), 1 << 14);
//! assert_eq!(I24::from_pcm_f32(0.5), I24::SILENCE);
//! ```

#![no_std]

mod conv;
mod pcm;

pub use conv::{FromSample, Sample};
pub use pcm::{I24, pcm16_from_f32};
