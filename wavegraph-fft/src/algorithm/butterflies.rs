//! Each butterfly computes a short discrete Fourier transform of a fixed
//! length `N`. The planner can use it alone or as a stage of a longer FFT.
//! These kernels use local temporaries and need no caller-provided scratch.
//!
//! For an odd prime length, pair samples `x[n]` and `x[N - n]`. In a given
//! bin their weights are complex conjugates `a + ib` and `a - ib`. The
//! pair contributes `a * (x[n] + x[N - n]) + ib * (x[n] - x[N - n])`.
//! The opposite bin uses the same sum and flips the sign of the second
//! term. This is why the prime kernels compute sums and differences first.

#![allow(
    clippy::arithmetic_side_effects,
    reason = "These fixed-size DFTs use floating-point sums and products, with indices bounded by the butterfly length."
)]

use num_complex::Complex;

use crate::{FftDirection, FftNum};

use crate::array_utils::{DoubleBuf, LoadStore};
use crate::twiddles;
use crate::{Direction, Fft, Length};

macro_rules! boilerplate_fft_butterfly {
    ($struct_name:ident, $len:expr, $direction_fn:expr) => {
        impl<T: FftNum> $struct_name<T> {
            #[inline(always)]
            pub(crate) fn perform_fft_butterfly(&self, buffer: impl LoadStore<T>) {
                self.perform_fft_contiguous(buffer);
            }
        }
        impl<T: FftNum> Fft<T> for $struct_name<T> {
            #[inline]
            fn process_immutable_with_scratch(
                &self,
                input: &[Complex<T>],
                output: &mut [Complex<T>],
                _scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                crate::fft_helper::fft_helper_immut(
                    input,
                    output,
                    &mut [],
                    self.len(),
                    0,
                    |in_chunk, out_chunk, _| {
                        self.perform_fft_butterfly(DoubleBuf {
                            input: in_chunk,
                            output: out_chunk,
                        });
                        Ok(())
                    },
                )
            }
            fn process_outofplace_with_scratch(
                &self,
                input: &mut [Complex<T>],
                output: &mut [Complex<T>],
                scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                self.process_immutable_with_scratch(input, output, scratch)
            }
            fn process_with_scratch(
                &self,
                buffer: &mut [Complex<T>],
                _scratch: &mut [Complex<T>],
            ) -> Result<(), crate::TransformError> {
                crate::fft_helper::fft_helper_inplace(buffer, &mut [], self.len(), 0, |chunk, _| {
                    self.perform_fft_butterfly(chunk);
                    Ok(())
                })
            }
            #[inline(always)]
            fn get_inplace_scratch_len(&self) -> usize {
                0
            }
            #[inline(always)]
            fn get_outofplace_scratch_len(&self) -> usize {
                0
            }
            #[inline(always)]
            fn get_immutable_scratch_len(&self) -> usize {
                0
            }
        }
        impl<T> Length for $struct_name<T> {
            #[inline(always)]
            fn len(&self) -> usize {
                $len
            }
        }
        impl<T> Direction for $struct_name<T> {
            #[inline(always)]
            fn fft_direction(&self) -> FftDirection {
                $direction_fn(self)
            }
        }
    };
}

/// One-point identity transform. Only the recorded direction changes.
#[derive(Debug)]
pub struct Butterfly1<T> {
    direction: FftDirection,
    _phantom: core::marker::PhantomData<T>,
}
impl<T: FftNum> Butterfly1<T> {
    /// Builds the 1-point butterfly for the requested transform direction.
    #[inline(always)]
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            direction,
            _phantom: core::marker::PhantomData,
        }
    }
}
impl<T: FftNum> Fft<T> for Butterfly1<T> {
    fn process_immutable_with_scratch(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        _scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        if input.len() != output.len() {
            return Err(crate::TransformError::LengthMismatch);
        }
        output.copy_from_slice(input);
        Ok(())
    }

    fn process_outofplace_with_scratch(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        self.process_immutable_with_scratch(input, output, scratch)
    }

    fn process_with_scratch(
        &self,
        _buffer: &mut [Complex<T>],
        _scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        Ok(())
    }

    fn get_inplace_scratch_len(&self) -> usize {
        0
    }

    fn get_outofplace_scratch_len(&self) -> usize {
        0
    }

    fn get_immutable_scratch_len(&self) -> usize {
        0
    }
}
impl<T> Length for Butterfly1<T> {
    fn len(&self) -> usize {
        1
    }
}
impl<T> Direction for Butterfly1<T> {
    fn fft_direction(&self) -> FftDirection {
        self.direction
    }
}

/// Two-point transform. The two bins are the sum and the difference of the samples.
#[derive(Debug)]
pub struct Butterfly2<T> {
    direction: FftDirection,
    _phantom: core::marker::PhantomData<T>,
}
boilerplate_fft_butterfly!(Butterfly2, 2, |this: &Butterfly2<_>| this.direction);
impl<T: FftNum> Butterfly2<T> {
    /// Builds the 2-point butterfly for the requested transform direction.
    #[inline(always)]
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            direction,
            _phantom: core::marker::PhantomData,
        }
    }
    #[inline(always)]
    fn perform_fft_strided(left: &mut Complex<T>, right: &mut Complex<T>) {
        let temp = *left + *right;

        *right = *left - *right;
        *left = temp;
    }
    #[inline(always)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        let value0 = buffer.load(0);
        let value1 = buffer.load(1);
        buffer.store(value0 + value1, 0);
        buffer.store(value0 - value1, 1);
    }
}

/// Three-point transform using one conjugate pair of cube roots of unity.
#[derive(Debug)]
pub struct Butterfly3<T> {
    /// Coefficient `exp(-2 pi i / 3)` for the forward transform or its conjugate for the inverse.
    pub twiddle: Complex<T>,
    direction: FftDirection,
}
boilerplate_fft_butterfly!(Butterfly3, 3, |this: &Butterfly3<_>| this.direction);
impl<T: FftNum> Butterfly3<T> {
    /// Builds the 3-point butterfly for the requested transform direction.
    #[inline(always)]
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            twiddle: twiddles::compute_twiddle(1, 3, direction),
            direction,
        }
    }

    /// Builds a butterfly in the opposite direction by conjugating the three-point coefficient.
    #[must_use]
    #[inline(always)]
    pub fn direction_of(fft: &Butterfly3<T>) -> Self {
        Self {
            twiddle: fft.twiddle.conj(),
            direction: fft.direction.opposite_direction(),
        }
    }
    #[inline(always)]
    fn perform_fft_strided(
        &self,
        val0: &mut Complex<T>,
        val1: &mut Complex<T>,
        val2: &mut Complex<T>,
    ) {
        let xp = *val1 + *val2;
        let xn = *val1 - *val2;
        let sum = *val0 + xp;

        let temp_a = *val0
            + Complex {
                re: self.twiddle.re * xp.re,
                im: self.twiddle.re * xp.im,
            };
        let temp_b = Complex {
            re: -self.twiddle.im * xn.im,
            im: self.twiddle.im * xn.re,
        };

        *val0 = sum;
        *val1 = temp_a + temp_b;
        *val2 = temp_a - temp_b;
    }

    #[inline(always)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        let mut a = buffer.load(0);
        let mut b = buffer.load(1);
        let mut c = buffer.load(2);
        self.perform_fft_strided(&mut a, &mut b, &mut c);
        buffer.store(a, 0);
        buffer.store(b, 1);
        buffer.store(c, 2);
    }
}

/// Four-point transform built from two-point sums, differences, and a quarter turn.
#[derive(Debug)]
pub struct Butterfly4<T> {
    direction: FftDirection,
    _phantom: core::marker::PhantomData<T>,
}
boilerplate_fft_butterfly!(Butterfly4, 4, |this: &Butterfly4<_>| this.direction);
impl<T: FftNum> Butterfly4<T> {
    /// Builds the 4-point butterfly for the requested transform direction.
    #[inline(always)]
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            direction,
            _phantom: core::marker::PhantomData,
        }
    }
    #[inline(always)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        let mut value0 = buffer.load(0);
        let mut value1 = buffer.load(1);
        let mut value2 = buffer.load(2);
        let mut value3 = buffer.load(3);

        self.perform_fft_strided(&mut value0, &mut value1, &mut value2, &mut value3);
        buffer.store(value0, 0);
        buffer.store(value1, 1);
        buffer.store(value2, 2);
        buffer.store(value3, 3);
    }

    #[inline(always)]
    fn perform_fft_strided(
        &self,
        value0: &mut Complex<T>,
        value1: &mut Complex<T>,
        value2: &mut Complex<T>,
        value3: &mut Complex<T>,
    ) {
        // Transform the even and odd samples separately.
        Butterfly2::perform_fft_strided(value0, value2);
        Butterfly2::perform_fft_strided(value1, value3);

        // The odd samples start one step later. At bin one this
        // contributes a quarter turn, with sign set by the direction.
        *value3 = twiddles::rotate_90(*value3, self.direction);

        // Combine matching bins, then restore frequency order.
        Butterfly2::perform_fft_strided(value0, value1);
        Butterfly2::perform_fft_strided(value2, value3);
        core::mem::swap(value1, value2);
    }
}

// Keep each public plan a distinct type. Only its length and the size
// of its private half-circle table vary between these implementations.
macro_rules! prime_butterfly {
    ($name:ident, $n:literal) => {
        #[doc = concat!("A ", stringify!($n), "-point transform using conjugate pairs of roots.")]
        #[derive(Debug)]
        pub struct $name<T> {
            roots: [Complex<T>; $n / 2],
            direction: FftDirection,
        }
        boilerplate_fft_butterfly!($name, $n, |this: &$name<_>| this.direction);
        impl<T: FftNum> $name<T> {
            /// Prepares the roots for the requested transform direction.
            #[must_use]
            pub fn new(direction: FftDirection) -> Self {
                Self {
                    roots: super::prime::roots::<T, $n, { $n / 2 }>(direction),
                    direction,
                }
            }

            #[inline(always)]
            fn perform_fft_contiguous(&self, buffer: impl LoadStore<T>) {
                super::prime::transform::<T, $n, { $n / 2 }>(&self.roots, buffer);
            }
        }
    };
}

prime_butterfly!(Butterfly5, 5);
prime_butterfly!(Butterfly11, 11);
prime_butterfly!(Butterfly13, 13);
prime_butterfly!(Butterfly17, 17);
prime_butterfly!(Butterfly19, 19);
prime_butterfly!(Butterfly23, 23);
prime_butterfly!(Butterfly29, 29);
prime_butterfly!(Butterfly31, 31);

/// Six-point Good-Thomas transform combining lengths two and three.
#[derive(Debug)]
pub struct Butterfly6<T> {
    butterfly3: Butterfly3<T>,
}
boilerplate_fft_butterfly!(Butterfly6, 6, |this: &Butterfly6<_>| this
    .butterfly3
    .fft_direction());
impl<T: FftNum> Butterfly6<T> {
    /// Builds the 6-point butterfly for the requested transform direction.
    #[inline(always)]
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            butterfly3: Butterfly3::new(direction),
        }
    }

    /// Builds a butterfly in the opposite direction by conjugating the three-point coefficient.
    #[must_use]
    #[inline(always)]
    pub fn direction_of(fft: &Butterfly6<T>) -> Self {
        Self {
            butterfly3: Butterfly3::direction_of(&fft.butterfly3),
        }
    }
    #[inline(always)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        //since GCD(2,3) == 1 we're going to hardcode a step of the Good-Thomas algorithm to avoid twiddle factors

        // step 1: reorder the input directly into the scratch. normally there's a whole thing to compute this ordering
        //but thankfully we can just precompute it and hardcode it
        let mut scratch_a = [buffer.load(0), buffer.load(2), buffer.load(4)];

        let mut scratch_b = [buffer.load(3), buffer.load(5), buffer.load(1)];

        // step 2: column FFTs
        self.butterfly3.perform_fft_contiguous(&mut scratch_a);
        self.butterfly3.perform_fft_contiguous(&mut scratch_b);

        // step 3: apply twiddle factors -- SKIPPED because good-thomas doesn't have twiddle factors :)

        // step 4: SKIPPED because the next FFTs will be non-contiguous

        // step 5: row FFTs
        Butterfly2::perform_fft_strided(&mut scratch_a[0], &mut scratch_b[0]);
        Butterfly2::perform_fft_strided(&mut scratch_a[1], &mut scratch_b[1]);
        Butterfly2::perform_fft_strided(&mut scratch_a[2], &mut scratch_b[2]);

        // step 6: reorder the result back into the buffer. again we would normally have to do an expensive computation
        // but instead we can precompute and hardcode the ordering
        // note that we're also rolling a transpose step into this reorder
        buffer.store(scratch_a[0], 0);
        buffer.store(scratch_b[1], 1);
        buffer.store(scratch_a[2], 2);
        buffer.store(scratch_b[0], 3);
        buffer.store(scratch_a[1], 4);
        buffer.store(scratch_b[2], 5);
    }
}

/// Seven-point transform using three pairs of inputs with conjugate weights.
/// This kernel accumulates in root order. Switching to the sample order
/// of the other prime kernels would change rounding in bins two and three.
#[derive(Debug)]
pub struct Butterfly7<T> {
    twiddle1: Complex<T>,
    twiddle2: Complex<T>,
    twiddle3: Complex<T>,
    direction: FftDirection,
}
boilerplate_fft_butterfly!(Butterfly7, 7, |this: &Butterfly7<_>| this.direction);
impl<T: FftNum> Butterfly7<T> {
    /// Builds the 7-point butterfly for the requested transform direction.
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            twiddle1: twiddles::compute_twiddle(1, 7, direction),
            twiddle2: twiddles::compute_twiddle(2, 7, direction),
            twiddle3: twiddles::compute_twiddle(3, 7, direction),
            direction,
        }
    }
    #[inline(never)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        let x16p = buffer.load(1) + buffer.load(6);
        let x16n = buffer.load(1) - buffer.load(6);
        let x25p = buffer.load(2) + buffer.load(5);
        let x25n = buffer.load(2) - buffer.load(5);
        let x34p = buffer.load(3) + buffer.load(4);
        let x34n = buffer.load(3) - buffer.load(4);
        let sum = buffer.load(0) + x16p + x25p + x34p;

        let x16re_a = buffer.load(0).re
            + self.twiddle1.re * x16p.re
            + self.twiddle2.re * x25p.re
            + self.twiddle3.re * x34p.re;
        let x16re_b =
            self.twiddle1.im * x16n.im + self.twiddle2.im * x25n.im + self.twiddle3.im * x34n.im;
        let x25re_a = buffer.load(0).re
            + self.twiddle1.re * x34p.re
            + self.twiddle2.re * x16p.re
            + self.twiddle3.re * x25p.re;
        let x25re_b =
            -self.twiddle1.im * x34n.im + self.twiddle2.im * x16n.im - self.twiddle3.im * x25n.im;
        let x34re_a = buffer.load(0).re
            + self.twiddle1.re * x25p.re
            + self.twiddle2.re * x34p.re
            + self.twiddle3.re * x16p.re;
        let x34re_b =
            -self.twiddle1.im * x25n.im + self.twiddle2.im * x34n.im + self.twiddle3.im * x16n.im;
        let x16im_a = buffer.load(0).im
            + self.twiddle1.re * x16p.im
            + self.twiddle2.re * x25p.im
            + self.twiddle3.re * x34p.im;
        let x16im_b =
            self.twiddle1.im * x16n.re + self.twiddle2.im * x25n.re + self.twiddle3.im * x34n.re;
        let x25im_a = buffer.load(0).im
            + self.twiddle1.re * x34p.im
            + self.twiddle2.re * x16p.im
            + self.twiddle3.re * x25p.im;
        let x25im_b =
            -self.twiddle1.im * x34n.re + self.twiddle2.im * x16n.re - self.twiddle3.im * x25n.re;
        let x34im_a = buffer.load(0).im
            + self.twiddle1.re * x25p.im
            + self.twiddle2.re * x34p.im
            + self.twiddle3.re * x16p.im;
        let x34im_b =
            self.twiddle1.im * x25n.re - self.twiddle2.im * x34n.re - self.twiddle3.im * x16n.re;

        let out1re = x16re_a - x16re_b;
        let out1im = x16im_a + x16im_b;
        let out2re = x25re_a - x25re_b;
        let out2im = x25im_a + x25im_b;
        let out3re = x34re_a - x34re_b;
        let out3im = x34im_a - x34im_b;
        let out4re = x34re_a + x34re_b;
        let out4im = x34im_a + x34im_b;
        let out5re = x25re_a + x25re_b;
        let out5im = x25im_a - x25im_b;
        let out6re = x16re_a + x16re_b;
        let out6im = x16im_a - x16im_b;

        buffer.store(sum, 0);
        buffer.store(
            Complex {
                re: out1re,
                im: out1im,
            },
            1,
        );
        buffer.store(
            Complex {
                re: out2re,
                im: out2im,
            },
            2,
        );
        buffer.store(
            Complex {
                re: out3re,
                im: out3im,
            },
            3,
        );
        buffer.store(
            Complex {
                re: out4re,
                im: out4im,
            },
            4,
        );
        buffer.store(
            Complex {
                re: out5re,
                im: out5im,
            },
            5,
        );
        buffer.store(
            Complex {
                re: out6re,
                im: out6im,
            },
            6,
        );
    }
}

/// Eight-point transform combining the even and odd four-point transforms.
#[derive(Debug)]
pub struct Butterfly8<T> {
    root2: T,
    direction: FftDirection,
}
boilerplate_fft_butterfly!(Butterfly8, 8, |this: &Butterfly8<_>| this.direction);
impl<T: FftNum> Butterfly8<T> {
    /// Builds the 8-point butterfly for the requested transform direction.
    ///
    /// # Panics
    ///
    /// Panics if `T` cannot represent the 45-degree rotation coefficient `1 / sqrt(2)`.
    #[inline(always)]
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            // At a 45-degree rotation the sine and cosine have equal
            // magnitude r, so 2 r^2 = 1 and r = 1 / sqrt(2).
            root2: T::from_f64(core::f64::consts::FRAC_1_SQRT_2)
                .expect("the FFT scalar must support 45-degree rotations"),
            direction,
        }
    }

    #[inline(always)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        let butterfly4 = Butterfly4::new(self.direction);

        //we're going to hardcode a step of mixed radix
        //aka we're going to do the six step algorithm

        // step 1: transpose the input into the scratch
        let mut scratch0 = [
            buffer.load(0),
            buffer.load(2),
            buffer.load(4),
            buffer.load(6),
        ];
        let mut scratch1 = [
            buffer.load(1),
            buffer.load(3),
            buffer.load(5),
            buffer.load(7),
        ];

        // step 2: column FFTs
        butterfly4.perform_fft_contiguous(&mut scratch0);
        butterfly4.perform_fft_contiguous(&mut scratch1);

        // step 3: apply twiddle factors
        scratch1[1] = (twiddles::rotate_90(scratch1[1], self.direction) + scratch1[1]) * self.root2;
        scratch1[2] = twiddles::rotate_90(scratch1[2], self.direction);
        scratch1[3] = (twiddles::rotate_90(scratch1[3], self.direction) - scratch1[3]) * self.root2;

        // step 4: transpose -- skipped because we're going to do the next FFTs non-contiguously

        // step 5: row FFTs
        for i in 0..4 {
            Butterfly2::perform_fft_strided(&mut scratch0[i], &mut scratch1[i]);
        }

        // The sums occupy bins 0 through 3 and the differences
        // occupy bins 4 through 7. Store them in frequency order.
        for (i, value) in scratch0.into_iter().enumerate() {
            buffer.store(value, i);
        }
        for (i, value) in scratch1.into_iter().enumerate() {
            buffer.store(value, i + 4);
        }
    }
}

/// Nine-point transform with two stages of three-point butterflies.
#[derive(Debug)]
pub struct Butterfly9<T> {
    butterfly3: Butterfly3<T>,
    twiddle1: Complex<T>,
    twiddle2: Complex<T>,
    twiddle4: Complex<T>,
}

#[cfg(feature = "dct")]
impl Butterfly9<f32> {
    /// The fixed 18-point type-IV plan borrows this forward FFT. The
    /// two radix-3 stages use exp(-2 pi i / 3). The intermediate products
    /// use exp(-2 pi i k / 9) for k = 1, 2, 4, rounded once to binary32.
    pub(crate) const FORWARD: Self = Self {
        butterfly3: Butterfly3 {
            twiddle: Complex::new(-0.5, -0.866_025_4),
            direction: FftDirection::Forward,
        },
        twiddle1: Complex::new(0.766_044_44, -0.642_787_64),
        twiddle2: Complex::new(0.173_648_18, -0.984_807_7),
        twiddle4: Complex::new(-0.939_692_6, -0.342_020_15),
    };
}

boilerplate_fft_butterfly!(Butterfly9, 9, |this: &Butterfly9<_>| this
    .butterfly3
    .fft_direction());
impl<T: FftNum> Butterfly9<T> {
    /// Builds the 9-point butterfly for the requested transform direction.
    #[inline(always)]
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            butterfly3: Butterfly3::new(direction),
            twiddle1: twiddles::compute_twiddle(1, 9, direction),
            twiddle2: twiddles::compute_twiddle(2, 9, direction),
            twiddle4: twiddles::compute_twiddle(4, 9, direction),
        }
    }
    #[inline(always)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        // algorithm: mixed radix with width=3 and height=3

        // step 1: transpose the input into the scratch
        let mut scratch0 = [buffer.load(0), buffer.load(3), buffer.load(6)];
        let mut scratch1 = [buffer.load(1), buffer.load(4), buffer.load(7)];
        let mut scratch2 = [buffer.load(2), buffer.load(5), buffer.load(8)];

        // step 2: column FFTs
        self.butterfly3.perform_fft_contiguous(&mut scratch0);
        self.butterfly3.perform_fft_contiguous(&mut scratch1);
        self.butterfly3.perform_fft_contiguous(&mut scratch2);

        // step 3: apply twiddle factors
        scratch1[1] = scratch1[1] * self.twiddle1;
        scratch1[2] = scratch1[2] * self.twiddle2;
        scratch2[1] = scratch2[1] * self.twiddle2;
        scratch2[2] = scratch2[2] * self.twiddle4;

        // step 4: SKIPPED because the next FFTs will be non-contiguous

        // step 5: row FFTs
        self.butterfly3
            .perform_fft_strided(&mut scratch0[0], &mut scratch1[0], &mut scratch2[0]);
        self.butterfly3
            .perform_fft_strided(&mut scratch0[1], &mut scratch1[1], &mut scratch2[1]);
        self.butterfly3
            .perform_fft_strided(&mut scratch0[2], &mut scratch1[2], &mut scratch2[2]);

        // step 6: copy the result into the output. normally we'd need to do a transpose here, but we can skip it because we skipped the transpose in step 4
        buffer.store(scratch0[0], 0);
        buffer.store(scratch0[1], 1);
        buffer.store(scratch0[2], 2);
        buffer.store(scratch1[0], 3);
        buffer.store(scratch1[1], 4);
        buffer.store(scratch1[2], 5);
        buffer.store(scratch2[0], 6);
        buffer.store(scratch2[1], 7);
        buffer.store(scratch2[2], 8);
    }
}

/// Twelve-point Good-Thomas transform combining lengths three and four.
#[derive(Debug)]
pub struct Butterfly12<T> {
    butterfly3: Butterfly3<T>,
    butterfly4: Butterfly4<T>,
}
boilerplate_fft_butterfly!(Butterfly12, 12, |this: &Butterfly12<_>| this
    .butterfly3
    .fft_direction());
impl<T: FftNum> Butterfly12<T> {
    /// Builds the 12-point butterfly for the requested transform direction.
    #[inline(always)]
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            butterfly3: Butterfly3::new(direction),
            butterfly4: Butterfly4::new(direction),
        }
    }
    #[inline(always)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        //since GCD(4,3) == 1 we're going to hardcode a step of the Good-Thomas algorithm to avoid twiddle factors

        // step 1: reorder the input directly into the scratch. normally there's a whole thing to compute this ordering
        //but thankfully we can just precompute it and hardcode it
        let mut scratch0 = [
            buffer.load(0),
            buffer.load(3),
            buffer.load(6),
            buffer.load(9),
        ];
        let mut scratch1 = [
            buffer.load(4),
            buffer.load(7),
            buffer.load(10),
            buffer.load(1),
        ];
        let mut scratch2 = [
            buffer.load(8),
            buffer.load(11),
            buffer.load(2),
            buffer.load(5),
        ];

        // step 2: column FFTs
        self.butterfly4.perform_fft_contiguous(&mut scratch0);
        self.butterfly4.perform_fft_contiguous(&mut scratch1);
        self.butterfly4.perform_fft_contiguous(&mut scratch2);

        // step 3: apply twiddle factors -- SKIPPED because good-thomas doesn't have twiddle factors :)

        // step 4: SKIPPED because the next FFTs will be non-contiguous

        // step 5: row FFTs
        self.butterfly3
            .perform_fft_strided(&mut scratch0[0], &mut scratch1[0], &mut scratch2[0]);
        self.butterfly3
            .perform_fft_strided(&mut scratch0[1], &mut scratch1[1], &mut scratch2[1]);
        self.butterfly3
            .perform_fft_strided(&mut scratch0[2], &mut scratch1[2], &mut scratch2[2]);
        self.butterfly3
            .perform_fft_strided(&mut scratch0[3], &mut scratch1[3], &mut scratch2[3]);

        // step 6: reorder the result back into the buffer. again we would normally have to do an expensive computation
        // but instead we can precompute and hardcode the ordering
        // note that we're also rolling a transpose step into this reorder
        buffer.store(scratch0[0], 0);
        buffer.store(scratch1[1], 1);
        buffer.store(scratch2[2], 2);
        buffer.store(scratch0[3], 3);
        buffer.store(scratch1[0], 4);
        buffer.store(scratch2[1], 5);
        buffer.store(scratch0[2], 6);
        buffer.store(scratch1[3], 7);
        buffer.store(scratch2[0], 8);
        buffer.store(scratch0[1], 9);
        buffer.store(scratch1[2], 10);
        buffer.store(scratch2[3], 11);
    }
}

/// Sixteen-point split-radix transform using one eight-point and two four-point transforms.
#[derive(Debug)]
pub struct Butterfly16<T> {
    butterfly8: Butterfly8<T>,
    twiddle1: Complex<T>,
    twiddle2: Complex<T>,
    twiddle3: Complex<T>,
}
boilerplate_fft_butterfly!(Butterfly16, 16, |this: &Butterfly16<_>| this
    .butterfly8
    .fft_direction());
impl<T: FftNum> Butterfly16<T> {
    /// Builds the 16-point butterfly for the requested transform direction.
    #[inline(always)]
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            butterfly8: Butterfly8::new(direction),
            twiddle1: twiddles::compute_twiddle(1, 16, direction),
            twiddle2: twiddles::compute_twiddle(2, 16, direction),
            twiddle3: twiddles::compute_twiddle(3, 16, direction),
        }
    }

    #[inline(never)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        let butterfly4 = Butterfly4::new(self.fft_direction());

        // we're going to hardcode a step of split radix
        // step 1: copy and reorder the  input into the scratch
        let mut scratch_evens = [
            buffer.load(0),
            buffer.load(2),
            buffer.load(4),
            buffer.load(6),
            buffer.load(8),
            buffer.load(10),
            buffer.load(12),
            buffer.load(14),
        ];

        let mut scratch_odds_n1 = [
            buffer.load(1),
            buffer.load(5),
            buffer.load(9),
            buffer.load(13),
        ];
        let mut scratch_odds_n3 = [
            buffer.load(15),
            buffer.load(3),
            buffer.load(7),
            buffer.load(11),
        ];

        // step 2: column FFTs
        self.butterfly8.perform_fft_contiguous(&mut scratch_evens);
        butterfly4.perform_fft_contiguous(&mut scratch_odds_n1);
        butterfly4.perform_fft_contiguous(&mut scratch_odds_n3);

        // step 3: apply twiddle factors
        scratch_odds_n1[1] = scratch_odds_n1[1] * self.twiddle1;
        scratch_odds_n3[1] = scratch_odds_n3[1] * self.twiddle1.conj();

        scratch_odds_n1[2] = scratch_odds_n1[2] * self.twiddle2;
        scratch_odds_n3[2] = scratch_odds_n3[2] * self.twiddle2.conj();

        scratch_odds_n1[3] = scratch_odds_n1[3] * self.twiddle3;
        scratch_odds_n3[3] = scratch_odds_n3[3] * self.twiddle3.conj();

        // step 4: cross FFTs
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[0], &mut scratch_odds_n3[0]);
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[1], &mut scratch_odds_n3[1]);
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[2], &mut scratch_odds_n3[2]);
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[3], &mut scratch_odds_n3[3]);

        // apply the butterfly 4 twiddle factor, which is just a rotation
        scratch_odds_n3[0] = twiddles::rotate_90(scratch_odds_n3[0], self.fft_direction());
        scratch_odds_n3[1] = twiddles::rotate_90(scratch_odds_n3[1], self.fft_direction());
        scratch_odds_n3[2] = twiddles::rotate_90(scratch_odds_n3[2], self.fft_direction());
        scratch_odds_n3[3] = twiddles::rotate_90(scratch_odds_n3[3], self.fft_direction());

        //step 5: copy/add/subtract data back to buffer
        buffer.store(scratch_evens[0] + scratch_odds_n1[0], 0);
        buffer.store(scratch_evens[1] + scratch_odds_n1[1], 1);
        buffer.store(scratch_evens[2] + scratch_odds_n1[2], 2);
        buffer.store(scratch_evens[3] + scratch_odds_n1[3], 3);
        buffer.store(scratch_evens[4] + scratch_odds_n3[0], 4);
        buffer.store(scratch_evens[5] + scratch_odds_n3[1], 5);
        buffer.store(scratch_evens[6] + scratch_odds_n3[2], 6);
        buffer.store(scratch_evens[7] + scratch_odds_n3[3], 7);
        buffer.store(scratch_evens[0] - scratch_odds_n1[0], 8);
        buffer.store(scratch_evens[1] - scratch_odds_n1[1], 9);
        buffer.store(scratch_evens[2] - scratch_odds_n1[2], 10);
        buffer.store(scratch_evens[3] - scratch_odds_n1[3], 11);
        buffer.store(scratch_evens[4] - scratch_odds_n3[0], 12);
        buffer.store(scratch_evens[5] - scratch_odds_n3[1], 13);
        buffer.store(scratch_evens[6] - scratch_odds_n3[2], 14);
        buffer.store(scratch_evens[7] - scratch_odds_n3[3], 15);
    }
}

/// Twenty-four-point mixed-radix transform combining lengths four and six.
#[derive(Debug)]
pub struct Butterfly24<T> {
    butterfly4: Butterfly4<T>,
    butterfly6: Butterfly6<T>,
    twiddle1: Complex<T>,
    twiddle2: Complex<T>,
    twiddle4: Complex<T>,
    twiddle5: Complex<T>,
    twiddle8: Complex<T>,
    twiddle10: Complex<T>,
    root2: T,
}
boilerplate_fft_butterfly!(Butterfly24, 24, |this: &Butterfly24<_>| this
    .butterfly4
    .fft_direction());
impl<T: FftNum> Butterfly24<T> {
    /// Builds the 24-point butterfly for the requested transform direction.
    ///
    /// # Panics
    ///
    /// Panics if `T` cannot represent the 45-degree rotation coefficient `1 / sqrt(2)`.
    #[inline(always)]
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            butterfly4: Butterfly4::new(direction),
            butterfly6: Butterfly6::new(direction),
            twiddle1: twiddles::compute_twiddle(1, 24, direction),
            twiddle2: twiddles::compute_twiddle(2, 24, direction),
            twiddle4: twiddles::compute_twiddle(4, 24, direction),
            twiddle5: twiddles::compute_twiddle(5, 24, direction),
            twiddle8: twiddles::compute_twiddle(8, 24, direction),
            twiddle10: twiddles::compute_twiddle(10, 24, direction),
            // At a 45-degree rotation the sine and cosine have equal
            // magnitude r, so 2 r^2 = 1 and r = 1 / sqrt(2).
            root2: T::from_f64(core::f64::consts::FRAC_1_SQRT_2)
                .expect("the FFT scalar must support 45-degree rotations"),
        }
    }
    #[inline(never)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        // algorithm: 6x4 mixed radix
        // step 1: transpose the input directly into the scratch.
        let mut scratch0 = [
            buffer.load(0),
            buffer.load(4),
            buffer.load(8),
            buffer.load(12),
            buffer.load(16),
            buffer.load(20),
        ];
        let mut scratch1 = [
            buffer.load(1),
            buffer.load(5),
            buffer.load(9),
            buffer.load(13),
            buffer.load(17),
            buffer.load(21),
        ];
        let mut scratch2 = [
            buffer.load(2),
            buffer.load(6),
            buffer.load(10),
            buffer.load(14),
            buffer.load(18),
            buffer.load(22),
        ];
        let mut scratch3 = [
            buffer.load(3),
            buffer.load(7),
            buffer.load(11),
            buffer.load(15),
            buffer.load(19),
            buffer.load(23),
        ];

        // step 2: column FFTs
        self.butterfly6.perform_fft_contiguous(&mut scratch0);
        self.butterfly6.perform_fft_contiguous(&mut scratch1);
        self.butterfly6.perform_fft_contiguous(&mut scratch2);
        self.butterfly6.perform_fft_contiguous(&mut scratch3);

        // step 3: apply twiddle factors
        scratch1[1] = scratch1[1] * self.twiddle1;
        scratch1[2] = scratch1[2] * self.twiddle2;
        scratch1[3] =
            (twiddles::rotate_90(scratch1[3], self.fft_direction()) + scratch1[3]) * self.root2;
        scratch1[4] = scratch1[4] * self.twiddle4;
        scratch1[5] = scratch1[5] * self.twiddle5;
        scratch2[1] = scratch2[1] * self.twiddle2;
        scratch2[2] = scratch2[2] * self.twiddle4;
        scratch2[3] = twiddles::rotate_90(scratch2[3], self.fft_direction());
        scratch2[4] = scratch2[4] * self.twiddle8;
        scratch2[5] = scratch2[5] * self.twiddle10;
        scratch3[1] =
            (twiddles::rotate_90(scratch3[1], self.fft_direction()) + scratch3[1]) * self.root2;
        scratch3[2] = twiddles::rotate_90(scratch3[2], self.fft_direction());
        scratch3[3] =
            (twiddles::rotate_90(scratch3[3], self.fft_direction()) - scratch3[3]) * self.root2;
        scratch3[4] = -scratch3[4];
        scratch3[5] =
            (twiddles::rotate_90(scratch3[5], self.fft_direction()) + scratch3[5]) * -self.root2;

        // step 4: SKIPPED because the next FFTs will be non-contiguous

        // step 5: row FFTs
        self.butterfly4.perform_fft_strided(
            &mut scratch0[0],
            &mut scratch1[0],
            &mut scratch2[0],
            &mut scratch3[0],
        );
        self.butterfly4.perform_fft_strided(
            &mut scratch0[1],
            &mut scratch1[1],
            &mut scratch2[1],
            &mut scratch3[1],
        );
        self.butterfly4.perform_fft_strided(
            &mut scratch0[2],
            &mut scratch1[2],
            &mut scratch2[2],
            &mut scratch3[2],
        );
        self.butterfly4.perform_fft_strided(
            &mut scratch0[3],
            &mut scratch1[3],
            &mut scratch2[3],
            &mut scratch3[3],
        );
        self.butterfly4.perform_fft_strided(
            &mut scratch0[4],
            &mut scratch1[4],
            &mut scratch2[4],
            &mut scratch3[4],
        );
        self.butterfly4.perform_fft_strided(
            &mut scratch0[5],
            &mut scratch1[5],
            &mut scratch2[5],
            &mut scratch3[5],
        );

        // step 6: copy back to the buffer. we can skip the transpose, because we skipped step 4
        buffer.store(scratch0[0], 0);
        buffer.store(scratch0[1], 1);
        buffer.store(scratch0[2], 2);
        buffer.store(scratch0[3], 3);
        buffer.store(scratch0[4], 4);
        buffer.store(scratch0[5], 5);
        buffer.store(scratch1[0], 6);
        buffer.store(scratch1[1], 7);
        buffer.store(scratch1[2], 8);
        buffer.store(scratch1[3], 9);
        buffer.store(scratch1[4], 10);
        buffer.store(scratch1[5], 11);
        buffer.store(scratch2[0], 12);
        buffer.store(scratch2[1], 13);
        buffer.store(scratch2[2], 14);
        buffer.store(scratch2[3], 15);
        buffer.store(scratch2[4], 16);
        buffer.store(scratch2[5], 17);
        buffer.store(scratch3[0], 18);
        buffer.store(scratch3[1], 19);
        buffer.store(scratch3[2], 20);
        buffer.store(scratch3[3], 21);
        buffer.store(scratch3[4], 22);
        buffer.store(scratch3[5], 23);
    }
}

/// Twenty-seven-point mixed-radix transform combining lengths three and nine.
#[derive(Debug)]
pub struct Butterfly27<T> {
    butterfly9: Butterfly9<T>,
    twiddles: [Complex<T>; 12],
}
boilerplate_fft_butterfly!(Butterfly27, 27, |this: &Butterfly27<_>| this
    .butterfly9
    .fft_direction());
impl<T: FftNum> Butterfly27<T> {
    /// Builds the 27-point butterfly for the requested transform direction.
    #[inline(always)]
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            butterfly9: Butterfly9::new(direction),
            twiddles: [
                twiddles::compute_twiddle(1, 27, direction),
                twiddles::compute_twiddle(2, 27, direction),
                twiddles::compute_twiddle(3, 27, direction),
                twiddles::compute_twiddle(4, 27, direction),
                twiddles::compute_twiddle(5, 27, direction),
                twiddles::compute_twiddle(6, 27, direction),
                twiddles::compute_twiddle(7, 27, direction),
                twiddles::compute_twiddle(8, 27, direction),
                twiddles::compute_twiddle(10, 27, direction),
                twiddles::compute_twiddle(12, 27, direction),
                twiddles::compute_twiddle(14, 27, direction),
                twiddles::compute_twiddle(16, 27, direction),
            ],
        }
    }

    #[inline(always)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        // algorithm: mixed radix with width=9 and height=3

        // step 1: transpose the input into the scratch
        let mut scratch0 = [
            buffer.load(0),
            buffer.load(3),
            buffer.load(6),
            buffer.load(9),
            buffer.load(12),
            buffer.load(15),
            buffer.load(18),
            buffer.load(21),
            buffer.load(24),
        ];
        let mut scratch1 = [
            buffer.load(1),
            buffer.load(1 + 3),
            buffer.load(1 + 6),
            buffer.load(1 + 9),
            buffer.load(1 + 12),
            buffer.load(1 + 15),
            buffer.load(1 + 18),
            buffer.load(1 + 21),
            buffer.load(1 + 24),
        ];
        let mut scratch2 = [
            buffer.load(2),
            buffer.load(2 + 3),
            buffer.load(2 + 6),
            buffer.load(2 + 9),
            buffer.load(2 + 12),
            buffer.load(2 + 15),
            buffer.load(2 + 18),
            buffer.load(2 + 21),
            buffer.load(2 + 24),
        ];

        // step 2: column FFTs
        self.butterfly9.perform_fft_contiguous(&mut scratch0);
        self.butterfly9.perform_fft_contiguous(&mut scratch1);
        self.butterfly9.perform_fft_contiguous(&mut scratch2);

        // step 3: apply twiddle factors
        scratch1[1] = scratch1[1] * self.twiddles[0];
        scratch1[2] = scratch1[2] * self.twiddles[1];
        scratch1[3] = scratch1[3] * self.twiddles[2];
        scratch1[4] = scratch1[4] * self.twiddles[3];
        scratch1[5] = scratch1[5] * self.twiddles[4];
        scratch1[6] = scratch1[6] * self.twiddles[5];
        scratch1[7] = scratch1[7] * self.twiddles[6];
        scratch1[8] = scratch1[8] * self.twiddles[7];
        scratch2[1] = scratch2[1] * self.twiddles[1];
        scratch2[2] = scratch2[2] * self.twiddles[3];
        scratch2[3] = scratch2[3] * self.twiddles[5];
        scratch2[4] = scratch2[4] * self.twiddles[7];
        scratch2[5] = scratch2[5] * self.twiddles[8];
        scratch2[6] = scratch2[6] * self.twiddles[9];
        scratch2[7] = scratch2[7] * self.twiddles[10];
        scratch2[8] = scratch2[8] * self.twiddles[11];

        // step 4: SKIPPED because the next FFTs will be non-contiguous

        // step 5: row FFTs
        self.butterfly9.butterfly3.perform_fft_strided(
            &mut scratch0[0],
            &mut scratch1[0],
            &mut scratch2[0],
        );
        self.butterfly9.butterfly3.perform_fft_strided(
            &mut scratch0[1],
            &mut scratch1[1],
            &mut scratch2[1],
        );
        self.butterfly9.butterfly3.perform_fft_strided(
            &mut scratch0[2],
            &mut scratch1[2],
            &mut scratch2[2],
        );
        self.butterfly9.butterfly3.perform_fft_strided(
            &mut scratch0[3],
            &mut scratch1[3],
            &mut scratch2[3],
        );
        self.butterfly9.butterfly3.perform_fft_strided(
            &mut scratch0[4],
            &mut scratch1[4],
            &mut scratch2[4],
        );
        self.butterfly9.butterfly3.perform_fft_strided(
            &mut scratch0[5],
            &mut scratch1[5],
            &mut scratch2[5],
        );
        self.butterfly9.butterfly3.perform_fft_strided(
            &mut scratch0[6],
            &mut scratch1[6],
            &mut scratch2[6],
        );
        self.butterfly9.butterfly3.perform_fft_strided(
            &mut scratch0[7],
            &mut scratch1[7],
            &mut scratch2[7],
        );
        self.butterfly9.butterfly3.perform_fft_strided(
            &mut scratch0[8],
            &mut scratch1[8],
            &mut scratch2[8],
        );

        // step 6: copy the result into the output. normally we'd need to do a transpose here, but we can skip it because we skipped the transpose in step 4
        buffer.store(scratch0[0], 0);
        buffer.store(scratch0[1], 1);
        buffer.store(scratch0[2], 2);
        buffer.store(scratch0[3], 3);
        buffer.store(scratch0[4], 4);
        buffer.store(scratch0[5], 5);
        buffer.store(scratch0[6], 6);
        buffer.store(scratch0[7], 7);
        buffer.store(scratch0[8], 8);

        buffer.store(scratch1[0], 9);
        buffer.store(scratch1[1], 9 + 1);
        buffer.store(scratch1[2], 9 + 2);
        buffer.store(scratch1[3], 9 + 3);
        buffer.store(scratch1[4], 9 + 4);
        buffer.store(scratch1[5], 9 + 5);
        buffer.store(scratch1[6], 9 + 6);
        buffer.store(scratch1[7], 9 + 7);
        buffer.store(scratch1[8], 9 + 8);

        buffer.store(scratch2[0], 18);
        buffer.store(scratch2[1], 18 + 1);
        buffer.store(scratch2[2], 18 + 2);
        buffer.store(scratch2[3], 18 + 3);
        buffer.store(scratch2[4], 18 + 4);
        buffer.store(scratch2[5], 18 + 5);
        buffer.store(scratch2[6], 18 + 6);
        buffer.store(scratch2[7], 18 + 7);
        buffer.store(scratch2[8], 18 + 8);
    }
}

/// Thirty-two-point split-radix transform using one sixteen-point and two eight-point transforms.
#[derive(Debug)]
pub struct Butterfly32<T> {
    butterfly16: Butterfly16<T>,
    butterfly8: Butterfly8<T>,
    twiddles: [Complex<T>; 7],
}
boilerplate_fft_butterfly!(Butterfly32, 32, |this: &Butterfly32<_>| this
    .butterfly8
    .fft_direction());
impl<T: FftNum> Butterfly32<T> {
    /// Builds the 32-point butterfly for the requested transform direction.
    #[must_use]
    pub fn new(direction: FftDirection) -> Self {
        Self {
            butterfly16: Butterfly16::new(direction),
            butterfly8: Butterfly8::new(direction),
            twiddles: [
                twiddles::compute_twiddle(1, 32, direction),
                twiddles::compute_twiddle(2, 32, direction),
                twiddles::compute_twiddle(3, 32, direction),
                twiddles::compute_twiddle(4, 32, direction),
                twiddles::compute_twiddle(5, 32, direction),
                twiddles::compute_twiddle(6, 32, direction),
                twiddles::compute_twiddle(7, 32, direction),
            ],
        }
    }

    #[inline(never)]
    fn perform_fft_contiguous(&self, mut buffer: impl LoadStore<T>) {
        // we're going to hardcode a step of split radix
        // step 1: copy and reorder the  input into the scratch
        let mut scratch_evens = [
            buffer.load(0),
            buffer.load(2),
            buffer.load(4),
            buffer.load(6),
            buffer.load(8),
            buffer.load(10),
            buffer.load(12),
            buffer.load(14),
            buffer.load(16),
            buffer.load(18),
            buffer.load(20),
            buffer.load(22),
            buffer.load(24),
            buffer.load(26),
            buffer.load(28),
            buffer.load(30),
        ];

        let mut scratch_odds_n1 = [
            buffer.load(1),
            buffer.load(5),
            buffer.load(9),
            buffer.load(13),
            buffer.load(17),
            buffer.load(21),
            buffer.load(25),
            buffer.load(29),
        ];
        let mut scratch_odds_n3 = [
            buffer.load(31),
            buffer.load(3),
            buffer.load(7),
            buffer.load(11),
            buffer.load(15),
            buffer.load(19),
            buffer.load(23),
            buffer.load(27),
        ];

        // step 2: column FFTs
        self.butterfly16.perform_fft_contiguous(&mut scratch_evens);
        self.butterfly8.perform_fft_contiguous(&mut scratch_odds_n1);
        self.butterfly8.perform_fft_contiguous(&mut scratch_odds_n3);

        // step 3: apply twiddle factors
        scratch_odds_n1[1] = scratch_odds_n1[1] * self.twiddles[0];
        scratch_odds_n3[1] = scratch_odds_n3[1] * self.twiddles[0].conj();

        scratch_odds_n1[2] = scratch_odds_n1[2] * self.twiddles[1];
        scratch_odds_n3[2] = scratch_odds_n3[2] * self.twiddles[1].conj();

        scratch_odds_n1[3] = scratch_odds_n1[3] * self.twiddles[2];
        scratch_odds_n3[3] = scratch_odds_n3[3] * self.twiddles[2].conj();

        scratch_odds_n1[4] = scratch_odds_n1[4] * self.twiddles[3];
        scratch_odds_n3[4] = scratch_odds_n3[4] * self.twiddles[3].conj();

        scratch_odds_n1[5] = scratch_odds_n1[5] * self.twiddles[4];
        scratch_odds_n3[5] = scratch_odds_n3[5] * self.twiddles[4].conj();

        scratch_odds_n1[6] = scratch_odds_n1[6] * self.twiddles[5];
        scratch_odds_n3[6] = scratch_odds_n3[6] * self.twiddles[5].conj();

        scratch_odds_n1[7] = scratch_odds_n1[7] * self.twiddles[6];
        scratch_odds_n3[7] = scratch_odds_n3[7] * self.twiddles[6].conj();

        // step 4: cross FFTs
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[0], &mut scratch_odds_n3[0]);
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[1], &mut scratch_odds_n3[1]);
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[2], &mut scratch_odds_n3[2]);
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[3], &mut scratch_odds_n3[3]);
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[4], &mut scratch_odds_n3[4]);
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[5], &mut scratch_odds_n3[5]);
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[6], &mut scratch_odds_n3[6]);
        Butterfly2::perform_fft_strided(&mut scratch_odds_n1[7], &mut scratch_odds_n3[7]);

        // apply the butterfly 4 twiddle factor, which is just a rotation
        scratch_odds_n3[0] = twiddles::rotate_90(scratch_odds_n3[0], self.fft_direction());
        scratch_odds_n3[1] = twiddles::rotate_90(scratch_odds_n3[1], self.fft_direction());
        scratch_odds_n3[2] = twiddles::rotate_90(scratch_odds_n3[2], self.fft_direction());
        scratch_odds_n3[3] = twiddles::rotate_90(scratch_odds_n3[3], self.fft_direction());
        scratch_odds_n3[4] = twiddles::rotate_90(scratch_odds_n3[4], self.fft_direction());
        scratch_odds_n3[5] = twiddles::rotate_90(scratch_odds_n3[5], self.fft_direction());
        scratch_odds_n3[6] = twiddles::rotate_90(scratch_odds_n3[6], self.fft_direction());
        scratch_odds_n3[7] = twiddles::rotate_90(scratch_odds_n3[7], self.fft_direction());

        //step 5: copy/add/subtract data back to buffer
        buffer.store(scratch_evens[0] + scratch_odds_n1[0], 0);
        buffer.store(scratch_evens[1] + scratch_odds_n1[1], 1);
        buffer.store(scratch_evens[2] + scratch_odds_n1[2], 2);
        buffer.store(scratch_evens[3] + scratch_odds_n1[3], 3);
        buffer.store(scratch_evens[4] + scratch_odds_n1[4], 4);
        buffer.store(scratch_evens[5] + scratch_odds_n1[5], 5);
        buffer.store(scratch_evens[6] + scratch_odds_n1[6], 6);
        buffer.store(scratch_evens[7] + scratch_odds_n1[7], 7);
        buffer.store(scratch_evens[8] + scratch_odds_n3[0], 8);
        buffer.store(scratch_evens[9] + scratch_odds_n3[1], 9);
        buffer.store(scratch_evens[10] + scratch_odds_n3[2], 10);
        buffer.store(scratch_evens[11] + scratch_odds_n3[3], 11);
        buffer.store(scratch_evens[12] + scratch_odds_n3[4], 12);
        buffer.store(scratch_evens[13] + scratch_odds_n3[5], 13);
        buffer.store(scratch_evens[14] + scratch_odds_n3[6], 14);
        buffer.store(scratch_evens[15] + scratch_odds_n3[7], 15);
        buffer.store(scratch_evens[0] - scratch_odds_n1[0], 16);
        buffer.store(scratch_evens[1] - scratch_odds_n1[1], 17);
        buffer.store(scratch_evens[2] - scratch_odds_n1[2], 18);
        buffer.store(scratch_evens[3] - scratch_odds_n1[3], 19);
        buffer.store(scratch_evens[4] - scratch_odds_n1[4], 20);
        buffer.store(scratch_evens[5] - scratch_odds_n1[5], 21);
        buffer.store(scratch_evens[6] - scratch_odds_n1[6], 22);
        buffer.store(scratch_evens[7] - scratch_odds_n1[7], 23);
        buffer.store(scratch_evens[8] - scratch_odds_n3[0], 24);
        buffer.store(scratch_evens[9] - scratch_odds_n3[1], 25);
        buffer.store(scratch_evens[10] - scratch_odds_n3[2], 26);
        buffer.store(scratch_evens[11] - scratch_odds_n3[3], 27);
        buffer.store(scratch_evens[12] - scratch_odds_n3[4], 28);
        buffer.store(scratch_evens[13] - scratch_odds_n3[5], 29);
        buffer.store(scratch_evens[14] - scratch_odds_n3[6], 30);
        buffer.store(scratch_evens[15] - scratch_odds_n3[7], 31);
    }
}

#[cfg(all(test, feature = "alloc"))]
mod unit_tests {
    use super::*;
    use crate::test_utils::check_fft_algorithm;

    //the tests for all butterflies will be identical except for the identifiers used and size
    //so it's ideal for a macro
    macro_rules! test_butterfly_func {
        ($test_name:ident, $struct_name:ident, $size:expr) => {
            #[test]
            fn $test_name() {
                let butterfly = $struct_name::new(FftDirection::Forward);
                check_fft_algorithm::<f32>(&butterfly, $size, FftDirection::Forward);

                let butterfly_direction = $struct_name::new(FftDirection::Inverse);
                check_fft_algorithm::<f32>(&butterfly_direction, $size, FftDirection::Inverse);
            }
        };
    }
    test_butterfly_func!(test_butterfly1, Butterfly1, 1);
    test_butterfly_func!(test_butterfly2, Butterfly2, 2);
    test_butterfly_func!(test_butterfly3, Butterfly3, 3);
    test_butterfly_func!(test_butterfly4, Butterfly4, 4);
    test_butterfly_func!(test_butterfly5, Butterfly5, 5);
    test_butterfly_func!(test_butterfly6, Butterfly6, 6);
    test_butterfly_func!(test_butterfly7, Butterfly7, 7);
    test_butterfly_func!(test_butterfly8, Butterfly8, 8);
    test_butterfly_func!(test_butterfly9, Butterfly9, 9);
    test_butterfly_func!(test_butterfly11, Butterfly11, 11);
    test_butterfly_func!(test_butterfly12, Butterfly12, 12);
    test_butterfly_func!(test_butterfly13, Butterfly13, 13);
    test_butterfly_func!(test_butterfly16, Butterfly16, 16);
    test_butterfly_func!(test_butterfly17, Butterfly17, 17);
    test_butterfly_func!(test_butterfly19, Butterfly19, 19);
    test_butterfly_func!(test_butterfly23, Butterfly23, 23);
    test_butterfly_func!(test_butterfly24, Butterfly24, 24);
    test_butterfly_func!(test_butterfly27, Butterfly27, 27);
    test_butterfly_func!(test_butterfly29, Butterfly29, 29);
    test_butterfly_func!(test_butterfly31, Butterfly31, 31);
    test_butterfly_func!(test_butterfly32, Butterfly32, 32);
}
