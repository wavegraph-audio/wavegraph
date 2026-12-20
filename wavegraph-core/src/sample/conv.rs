//! Conversions preserve signal level between PCM and float formats.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Narrowing deliberately drops low bits, rounds to f32, or truncates and saturates floats."
)]

use super::{I24, pcm16_from_f32};

/// A sample that can be converted to another format by [`FromSample`].
pub trait Sample: Copy {
    /// The zero-amplitude value in this format.
    const SILENCE: Self;

    /// Convert to the requested sample format.
    #[inline]
    #[must_use]
    fn to_sample<T: FromSample<Self>>(self) -> T {
        T::from_sample(self)
    }
}

impl Sample for i16 {
    const SILENCE: Self = 0;
}
impl Sample for u16 {
    const SILENCE: Self = 1 << 15;
}
impl Sample for I24 {
    const SILENCE: Self = I24::SILENCE;
}
impl Sample for i32 {
    const SILENCE: Self = 0;
}
impl Sample for f32 {
    const SILENCE: Self = 0.0;
}
impl Sample for f64 {
    const SILENCE: Self = 0.0;
}

/// Convert a sample without changing its signal level.
///
/// Narrowing integer PCM discards low bits. Float-to-integer conversion
/// truncates toward zero, clips at the rails, and maps NaN to silence.
pub trait FromSample<S> {
    /// Convert from the source format.
    #[must_use]
    fn from_sample(sample: S) -> Self;
}

impl<S> FromSample<S> for S {
    #[inline]
    fn from_sample(sample: S) -> Self {
        sample
    }
}

macro_rules! convert {
    ($s:ident: $src:ty => $dst:ty, $expr:expr) => {
        impl FromSample<$src> for $dst {
            #[inline]
            fn from_sample($s: $src) -> Self {
                $expr
            }
        }
    };
}

// The negative rail of a signed N-bit word is -2^(N-1). Matching
// normalized levels across a change in width therefore takes a shift
// by the difference in widths. Arithmetic right shifts preserve the sign.
convert!(s: i16 => I24, I24::new_unchecked(i32::from(s) << 8));
convert!(s: i16 => i32, i32::from(s) << 16);
convert!(s: I24 => i16, (s.inner() >> 8) as i16);
convert!(s: I24 => i32, s.inner() << 8);
convert!(s: i32 => i16, (s >> 16) as i16);
convert!(s: i32 => I24, I24::new_unchecked(s >> 8));

// Divide by the magnitude of the negative rail to map it to -1. The
// three divisors are 2^15, 2^23, and 2^31. The inverse scales first,
// then clips so that +1 lands on the positive rail without wrapping.
convert!(s: i16 => f32, f32::from(s) / 32_768.0);
convert!(s: I24 => f32, s.inner() as f32 / 8_388_608.0);
convert!(s: i32 => f32, s as f32 / 2_147_483_648.0);
convert!(s: f32 => i16, pcm16_from_f32(s * 32_768.0));
convert!(s: f32 => I24, I24::from_pcm_f32(s * 8_388_608.0));
convert!(s: f32 => i32, (s * 2_147_483_648.0) as i32);

convert!(s: i16 => f64, f64::from(s) / 32_768.0);
convert!(s: I24 => f64, f64::from(s.inner()) / 8_388_608.0);
convert!(s: i32 => f64, f64::from(s) / 2_147_483_648.0);
convert!(s: f64 => i16, (s * 32_768.0) as i16);
convert!(s: f64 => I24, I24::from_pcm_i32((s * 8_388_608.0) as i32));
convert!(s: f64 => i32, (s * 2_147_483_648.0) as i32);

convert!(s: f32 => f64, f64::from(s));
convert!(s: f64 => f32, s as f32);

// The sampler also renders offset-binary PCM16. Bias only at the boundary
// so that silence, truncation, and clipping follow the signed PCM16 path.
convert!(s: i16 => u16, u16::from_ne_bytes(s.to_ne_bytes()) ^ u16::SILENCE);
convert!(s: u16 => i16, i16::from_ne_bytes((s ^ u16::SILENCE).to_ne_bytes()));
convert!(s: u16 => I24, I24::from_sample(i16::from_sample(s)));
convert!(s: u16 => i32, i32::from_sample(i16::from_sample(s)));
convert!(s: u16 => f32, f32::from_sample(i16::from_sample(s)));
convert!(s: u16 => f64, f64::from_sample(i16::from_sample(s)));
convert!(s: I24 => u16, u16::from_sample(i16::from_sample(s)));
convert!(s: i32 => u16, u16::from_sample(i16::from_sample(s)));
convert!(s: f32 => u16, u16::from_sample(i16::from_sample(s)));
convert!(s: f64 => u16, u16::from_sample(i16::from_sample(s)));
