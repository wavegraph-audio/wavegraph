// The magnitude of each negative rail is a power of two, exact in f32.
#[allow(
    clippy::cast_precision_loss,
    reason = "The only rails are 2^15 and 2^23."
)]
#[expect(
    unsafe_code,
    reason = "The rail check permits a single truncating conversion on the audio path."
)]
#[inline]
fn signed_pcm<const RAIL: i32>(sample: f32) -> i32 {
    let rail = RAIL as f32;
    if sample.abs() < rail {
        // SAFETY: the ordered comparison excludes NaN and infinities. Every
        // remaining value truncates to an i32 within the selected PCM rails.
        unsafe { sample.to_int_unchecked::<i32>() }
    } else {
        clipped_pcm(sample, RAIL)
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Both rails are positive and fit in i32."
)]
#[cold]
fn clipped_pcm(sample: f32, rail: i32) -> i32 {
    if sample.is_nan() {
        0
    } else if sample.is_sign_negative() {
        -rail
    } else {
        rail - 1
    }
}

/// Quantize a float in signed 16-bit PCM units, truncating toward zero.
/// Clip overloads to the corresponding rail and map NaN to silence.
#[allow(
    clippy::cast_possible_truncation,
    reason = "The quantizer clips to the i16 range."
)]
#[inline]
#[must_use]
pub fn pcm16_from_f32(sample: f32) -> i16 {
    signed_pcm::<32_768>(sample) as i16
}

/// Signed 24-bit PCM stored right-aligned in a native-endian `i32`.
///
/// Every sample lies in `-8_388_608..=8_388_607`. This keeps the sign
/// intact when converting to narrower PCM by dropping low bits.
///
/// Use [`Self::from_pcm_i32`] for a mixer accumulator in 24-bit units and
/// [`super::FromSample`] to rescale a full-width 32-bit signal.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct I24(i32);

impl I24 {
    /// Negative full scale.
    pub const MIN: Self = Self(-8_388_608);
    /// Positive full scale.
    pub const MAX: Self = Self(8_388_607);
    /// Zero amplitude.
    pub const SILENCE: Self = Self(0);

    /// Return a word only if it fits in 24 signed bits.
    #[must_use]
    pub const fn new(word: i32) -> Option<Self> {
        if word < Self::MIN.0 || word > Self::MAX.0 {
            None
        } else {
            Some(Self(word))
        }
    }

    /// Compatibility alias for [`Self::from_pcm_i32`].
    ///
    /// Earlier versions stored out-of-range words verbatim. This constructor
    /// now clips them to the nearest rail. In-range words are unchanged.
    #[must_use]
    #[inline]
    pub const fn new_unchecked(word: i32) -> Self {
        Self::from_pcm_i32(word)
    }

    /// Clip an integer in 24-bit PCM units without rescaling it.
    #[must_use]
    #[inline]
    pub const fn from_pcm_i32(word: i32) -> Self {
        if word < Self::MIN.0 {
            Self::MIN
        } else if word > Self::MAX.0 {
            Self::MAX
        } else {
            Self(word)
        }
    }

    /// Apply a fader in units of 1/128, limited to silence through unity.
    /// The signed shift rounds negative fractions toward minus infinity.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The product of a Q23 count and a level in 0..=128 fits in i32."
    )]
    #[inline]
    #[must_use]
    pub fn attenuate(self, level: i32) -> Self {
        // The scaled value lies between the original count and zero.
        // Both endpoints are integers, so flooring stays in that interval.
        // The Q23 attenuation proof lets us omit a second sample clamp.
        Self((self.0 * level.clamp(0, 128)) >> 7)
    }

    /// Interpolate two signed PCM16 samples in Q23 units. A fraction of
    /// zero selects `a` and `steps` selects `b`. Clamp the position to
    /// this closed interval before computing the displacement.
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "The numerator fits in 40 magnitude bits and the result lies between Q23 endpoints."
    )]
    #[inline]
    #[must_use]
    pub fn interpolate_pcm16(a: i16, b: i16, fraction: i64, steps: core::num::NonZeroU16) -> Self {
        // One PCM16 count spans 256 Q23 counts. The endpoint difference
        // and the position each have magnitude at most 65535, so the
        // numerator below has magnitude less than 2^40.
        let steps = i64::from(steps.get());
        let t = fraction.clamp(0, steps);
        let delta = i64::from(b) - i64::from(a);

        // Round only the displacement toward zero. Even on a descending
        // ramp this keeps the result between a * 256 and b * 256.
        let value = (i64::from(a) << 8) + delta * t * 256 / steps;
        Self(value as i32)
    }

    /// Truncate a float in 24-bit PCM units toward zero, clipping overloads
    /// and mapping NaN to silence.
    #[must_use]
    #[inline]
    pub fn from_pcm_f32(sample: f32) -> Self {
        Self(signed_pcm::<8_388_608>(sample))
    }

    /// Return the sign-extended PCM word.
    #[must_use]
    #[inline]
    pub const fn inner(self) -> i32 {
        self.0
    }

    /// Borrow the underlying PCM words without copying or changing their scale.
    #[expect(
        unsafe_code,
        reason = "Borrow the transparent PCM words as a zero-copy audio buffer."
    )]
    #[must_use]
    pub fn as_i32_slice(samples: &[Self]) -> &[i32] {
        // SAFETY: each transparent I24 contains one initialized i32 with
        // the same alignment and stride. The cast preserves the slice's
        // non-null pointer and byte extent, including for an empty slice.
        // The result shares the input's borrow and lifetime.
        unsafe { core::slice::from_raw_parts(samples.as_ptr().cast(), samples.len()) }
    }
}
