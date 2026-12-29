//! AC791N hardware transforms for `f32` audio.
//!
//! Prepare a plan once with the BSP's checked configuration constructor.
//! The AC791N supports specific radix schedules. A length with only
//! factors 2, 3, and 5 can still be absent from its tables.
//! Keep the [`Engine`] on the audio worker. Each transform borrows it
//! exclusively and uses its internal SRAM directly for integer conversion.
//!
//! The [raw engine] computes an unscaled forward sum and divides the
//! inverse by `P = 2^floor(log2 N)`. Thus the raw round trip gains
//! `N/P`. The [SDK wrapper] cancels this with `P/N` (4/5 at 160,
//! 8/15 at 240). WaveGraph's unnormalized inverse needs just `P`
//! after undoing the input scale. Do not use a pre-normalized driver.
//!
//! [raw engine]: https://github.com/joakimeriksson/fm1-emu/blob/80943d68cb508865701e057a755be468e51d8837/crates/fm1-soc/src/hwdsp.rs#L207-L239
//! [SDK wrapper]: https://github.com/GizClaw/fw-AC791N_SDK/blob/eb04f1966cf2b7cbb72cbb54db906bcb293b5a4a/apps/common/jl_math/jl_fft.c#L761-L815

#![forbid(unsafe_code)]

use crate::{Direction, FftDirection, ForwardFft, Length, PackedRealFft};
use core::fmt;
use num_complex::Complex32;

#[cfg(feature = "dct")]
mod cosine;
#[cfg(feature = "dct")]
pub use cosine::Dct23;
#[cfg(feature = "dct")]
mod type4;
#[cfg(feature = "dct")]
pub use type4::Dct4;

/// Metadata decoded from the command that the engine will actually run.
/// Implement this for the engine's command type, independently of the
/// callback that selects a command. Validation runs only at planning time.
pub trait Configuration: Copy {
    /// Number of time-domain samples.
    fn points(&self) -> usize;
    /// Whether the engine uses the real layout.
    fn is_real(&self) -> bool;
    /// Whether the engine applies the inverse transform.
    fn is_inverse(&self) -> bool;
}

/// An exclusive AC791N engine using the BSP's prepared configuration `P`.
///
/// The board owns the DMA storage for the entire transfer, including
/// after a timeout. It must deny access until writes have stopped.
pub trait Engine<P> {
    /// The driver's failure, including a busy or timed-out peripheral.
    type Error;

    /// Access the same internal SRAM before and after a job.
    ///
    /// # Errors
    ///
    /// Return an error if the buffer is still owned by the peripheral.
    fn words(&mut self) -> Result<&mut [i32], Self::Error>;

    /// Run one in-place, raw integer FFT, waiting for completion.
    ///
    /// # Errors
    ///
    /// Propagate submission failures and timeouts to the caller.
    fn run(&mut self, plan: P) -> Result<(), Self::Error>;
}

/// A rejected block or a failure reported by the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// The sample or bin count does not match the plan.
    Length,
    /// A forward-only resource was given an inverse plan.
    InvalidDirection,
    /// The caller's work buffer is too short.
    InsufficientScratch,
    /// The board's DMA buffer is too short for this transform.
    Storage,
    /// A contributing sample is infinite or NaN.
    NonFinite,
    /// The block is too quiet to scale with a normal `f32` multiplier.
    Underflow,
    /// The BSP rejected the job or could not complete it.
    Engine(E),
}

impl<E: fmt::Debug> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Length => "incorrect transform dimensions",
            Self::InvalidDirection => "expected a forward FFT plan",
            Self::InsufficientScratch => "insufficient transform scratch",
            Self::Storage => "insufficient FFT DMA storage",
            Self::NonFinite => "non-finite transform input",
            Self::Underflow => "transform input too small to scale",
            Self::Engine(error) => return write!(f, "FFT engine failure ({error:?})"),
        })
    }
}

impl<E: fmt::Debug> core::error::Error for Error<E> {}

/// A prepared hardware command and the exponents needed for its scale.
#[derive(Clone, Copy, Debug)]
struct Job<P> {
    plan: P,
    words: usize,
    target: u32,
    restore: u32,
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "10 <= n <= 2048 and binary32 exponents fit u32 arithmetic below"
)]
impl<P: Copy> Job<P> {
    fn new(plan: P, n: usize, real: bool, inverse: bool) -> Option<Self>
    where
        P: Configuration,
    {
        // A selector can return a different command even when the requested
        // length is supported. Check the command before deriving the DMA
        // footprint or the direction-dependent scale.
        if plan.points() != n || plan.is_real() != real || plan.is_inverse() != inverse {
            return None;
        }
        // A complex job has N pairs. A real job stores N/2 + 1 complex
        // bins, including DC and Nyquist, in the same allocation.
        let words = if real { n + 2 } else { 2 * n };
        let (target, restore) = if inverse {
            // The inverse divides by P, so N/P < 2. Keep inverse peaks
            // below 2^24, the exact integer range of binary32.
            (23, n.ilog2())
        } else {
            // A 960-point real forward pulse first showed a large error
            // at 2^27 on the FM-1. Keep the sum of absolute integer
            // inputs strictly below that value for all forward jobs.
            // W = words covers every scalar lane, including both parts
            // of complex samples. With k = floor(log2 W), W < 2^(k+1).
            // A target exponent of 25-k allows rounding each lane up to
            // 2^(26-k), so even W such lanes sum to less than 2^27.
            (25 - words.ilog2(), 0)
        };
        Some(Self {
            plan,
            words,
            target,
            restore,
        })
    }

    fn execute<'a, E: Engine<P>>(
        &self,
        engine: &'a mut E,
        input: impl Iterator<Item = Complex32> + Clone,
    ) -> Result<(&'a [i32], f32), Error<E::Error>> {
        // Absolute binary32 bit patterns sort in magnitude order.
        // A NaN or infinity outranks every finite value. Extract the
        // exponent once for the whole block, outside the conversion loop.
        let magnitudes = input.clone().map(|z| (z.re.abs(), z.im.abs()));
        let (peak, sum) = if self.restore == 0 {
            // A sparse spectrum entering a second DCT-IV can have a
            // large peak but few contributing bins. Accumulate the
            // absolute lane sum in the same pass to retain quiet bins.
            magnitudes.fold((0_u32, 0.0_f32), |(p, s), (a, b)| {
                (p.max(a.to_bits()).max(b.to_bits()), s + (a + b))
            })
        } else {
            (
                magnitudes
                    .map(|(a, b)| a.to_bits().max(b.to_bits()))
                    .max()
                    .unwrap_or(0),
                0.0,
            )
        };
        if peak >= f32::INFINITY.to_bits() {
            return Err(Error::NonFinite);
        }
        if peak == 0 {
            let words = engine
                .words()
                .map_err(Error::Engine)?
                .get_mut(..self.words)
                .ok_or(Error::Storage)?;
            words.fill(0);
            return Ok((words, 1.0));
        }

        // For biased exponent e, S = 2^(target - (e-127)). Build S
        // and P/S directly from their biased exponents.
        let exponent = peak >> 23;
        let mut scale = 254 + self.target - exponent;

        if self.restore == 0 {
            // Each Fourier weight has magnitude one, so the absolute
            // lane sum bounds every output. Allow for underestimation
            // before using that sum to recover precision on sparse inputs.
            // At most 2048 pair sums accumulate in binary32. Along any
            // path, 2050 roundings (including the padding multiply) lose
            // at most 2050 x 2^-24 of a nonnegative sum. Rounding up to
            // 4096 lanes to integers adds at most 2048 units. Padding
            // by 1/1024 covers both at the 2^27 boundary.
            let padded = sum * (1.0 + 1.0 / 1024.0);
            if padded.is_finite() {
                // Either bound suffices. Use the larger scale, keeping
                // each lane within the exact integer range of binary32.
                let by_sum = 254 + 26 - (padded.to_bits() >> 23);
                let by_lane = 254 + 23 - exponent;
                scale = scale.max(by_sum.min(by_lane));
            }
        }

        // Reject a peak so small that the chosen pair of multipliers
        // cannot both be represented as normal binary32 values.
        if scale > 253 {
            return Err(Error::Underflow);
        }
        let encode = f32::from_bits(scale << 23);
        let decode = f32::from_bits((254 + self.restore - scale) << 23);

        // Round once on the way into the integer engine. The extra
        // pair at the end of a real forward buffer is output only.
        let words = engine
            .words()
            .map_err(Error::Engine)?
            .get_mut(..self.words)
            .ok_or(Error::Storage)?;
        for (dst, z) in words.as_chunks_mut::<2>().0.iter_mut().zip(input) {
            *dst = [quantize(z.re * encode), quantize(z.im * encode)];
        }
        engine.run(self.plan).map_err(Error::Engine)?;
        let output = engine
            .words()
            .map_err(Error::Engine)?
            .get(..self.words)
            .ok_or(Error::Storage)?;
        Ok((output, decode))
    }
}

/// Round a scaled, finite lane to nearest with ties to even. Converting
/// both members of a pair this way avoids two libm calls on pi32v2.
#[inline(always)]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the scale bounds the unsigned magnitude by 2^24"
)]
fn quantize(x: f32) -> i32 {
    // Binary32 values from B = 2^23 to 2B have spacing one. Adding B
    // rounds a smaller magnitude into that interval. Its bit distance
    // from B is exactly the rounded integer, even at the upper endpoint.
    const B: f32 = 8_388_608.0;
    let y = x.abs();
    debug_assert!(y <= 2.0 * B);
    let magnitude = if y < B {
        (y + B).to_bits() - B.to_bits()
    } else {
        // In the upper octave the input is already integral. Count from
        // B without adding it in floating point, which could lose a bit.
        (1 << 23) + (y.to_bits() - B.to_bits())
    };
    let word = magnitude.cast_signed();
    if x.is_sign_negative() { -word } else { word }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "round each signed 29-bit result once to the output format"
)]
fn unpack(words: &[i32], scale: f32, bins: &mut [Complex32]) {
    for (z, &[re, im]) in bins.iter_mut().zip(words.as_chunks::<2>().0) {
        *z = Complex32::new(re as f32 * scale, im as f32 * scale);
    }
}

/// A complex hardware FFT in one direction. The plan owns no buffers.
#[derive(Clone, Copy, Debug)]
pub struct ComplexFft<P> {
    job: Job<P>,
    direction: FftDirection,
}

impl<P> Length for ComplexFft<P> {
    fn len(&self) -> usize {
        self.job.words / 2
    }
}

impl<P> Direction for ComplexFft<P> {
    fn fft_direction(&self) -> FftDirection {
        self.direction
    }
}

impl<P: Copy> ComplexFft<P> {
    /// Pass a checked complex command selector. Returns `None` if
    /// the board has no matching schedule for this length and direction.
    pub fn new(
        n: usize,
        direction: FftDirection,
        configure: impl FnOnce(usize, bool) -> Option<P>,
    ) -> Option<Self>
    where
        P: Configuration,
    {
        if !(10..=2048).contains(&n) {
            return None;
        }
        let inverse = direction == FftDirection::Inverse;
        let job = Job::new(configure(n, inverse)?, n, false, inverse)?;
        Some(Self { job, direction })
    }

    /// Whether the engine has room for both words of every complex sample.
    #[must_use]
    pub fn fits_storage(&self, words: usize) -> bool {
        self.len() <= words / 2
    }

    /// Replace one block with its unnormalized transform.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on an invalid block or driver failure. The block
    /// remains unchanged on failure.
    pub fn process<E: Engine<P>>(
        &self,
        engine: &mut E,
        block: &mut [Complex32],
    ) -> Result<(), Error<E::Error>> {
        if block.len() != self.len() {
            return Err(Error::Length);
        }
        let input = block.iter().copied();
        let (words, scale) = self.job.execute(engine, input)?;
        unpack(words, scale, block);
        Ok(())
    }
}

/// A set of prepared forward plans sharing one exclusive execution resource.
///
/// Bind the plans once at decoder setup. Only a length lookup is needed
/// per block. For instance, AAC-LC switches between 512 and 64 points
/// without rebuilding commands or allocating separate DMA buffers.
#[derive(Debug)]
pub struct ForwardEngine<'a, P, E> {
    plans: &'a [ComplexFft<P>],
    engine: &'a mut E,
}

impl<'a, P: Copy, E: Engine<P>> ForwardEngine<'a, P, E> {
    /// Check the schedules and the storage of this particular engine.
    ///
    /// # Errors
    ///
    /// Rejects inverse plans, insufficient DMA capacity, and a driver
    /// that cannot currently lend its storage. No job is started.
    pub fn new(plans: &'a [ComplexFft<P>], engine: &'a mut E) -> Result<Self, Error<E::Error>> {
        let words = engine.words().map_err(Error::Engine)?.len();
        for plan in plans {
            if plan.fft_direction() != FftDirection::Forward {
                return Err(Error::InvalidDirection);
            }
            if !plan.fits_storage(words) {
                return Err(Error::Storage);
            }
        }
        Ok(Self { plans, engine })
    }
}

impl<P: Copy, E: Engine<P>> ForwardFft for ForwardEngine<'_, P, E> {
    type Error = Error<E::Error>;

    fn supports(&self, len: usize) -> bool {
        self.plans.iter().any(|plan| plan.len() == len)
    }

    fn forward(&mut self, block: &mut [Complex32]) -> Result<(), Self::Error> {
        let plan = self
            .plans
            .iter()
            .find(|plan| plan.len() == block.len())
            .ok_or(Error::Length)?;
        plan.process(self.engine, block)
    }
}

/// A bidirectional real FFT using the engine's native half spectrum.
///
/// The first and last bins represent DC and Nyquist. Both are real.
/// Layout and round-trip gain match [`crate::RealFft`].
#[derive(Clone, Copy, Debug)]
pub struct RealFft<P> {
    forward: Job<P>,
    inverse: Job<P>,
    n: usize,
}

impl<P> Length for RealFft<P> {
    fn len(&self) -> usize {
        self.n
    }
}

impl<P: Copy> RealFft<P> {
    /// Pass a checked real command selector. Returns `None` unless
    /// the BSP supports both directions at this even length.
    pub fn new(n: usize, mut configure: impl FnMut(usize, bool) -> Option<P>) -> Option<Self>
    where
        P: Configuration,
    {
        if !(20..=2048).contains(&n) || !n.is_multiple_of(2) {
            return None;
        }
        Some(Self {
            forward: Job::new(configure(n, false)?, n, true, false)?,
            inverse: Job::new(configure(n, true)?, n, true, true)?,
            n,
        })
    }

    /// Number of complex bins, including both endpoints.
    #[must_use]
    pub fn bins_len(&self) -> usize {
        self.forward.words / 2
    }

    /// Whether every complex bin, including Nyquist, fits in the engine.
    #[must_use]
    pub fn fits_storage(&self, words: usize) -> bool {
        self.bins_len() <= words / 2
    }

    /// Analyze adjacent real pairs in the layout of [`crate::RealFft::forward_packed`].
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on invalid input or a driver failure. No output
    /// is committed until the engine succeeds.
    pub fn forward_packed<E: Engine<P>>(
        &self,
        engine: &mut E,
        data: &mut [Complex32],
    ) -> Result<(), Error<E::Error>> {
        if data.len() != self.bins_len() {
            return Err(Error::Length);
        }
        let input = data[..self.n / 2].iter().copied();
        let (words, scale) = self.forward.execute(engine, input)?;
        unpack(words, scale, data);
        data[0].im = 0.0;
        data[self.n / 2].im = 0.0;
        Ok(())
    }

    /// Restore adjacent real pairs. The last slot is cleared.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on invalid input or a driver failure, leaving
    /// the spectrum unchanged.
    pub fn inverse_packed<E: Engine<P>>(
        &self,
        engine: &mut E,
        data: &mut [Complex32],
    ) -> Result<(), Error<E::Error>> {
        if data.len() != self.bins_len() {
            return Err(Error::Length);
        }
        // The real inverse mixes the imaginary endpoints into the
        // opposite real endpoints. Exclude both from scaling and DMA.
        let m = self.n / 2;
        let input = data.iter().enumerate().map(|(k, &z)| {
            if k == 0 || k == m {
                Complex32::from(z.re)
            } else {
                z
            }
        });
        let (words, scale) = self.inverse.execute(engine, input)?;
        unpack(&words[..self.n], scale, &mut data[..m]);
        data[m] = Complex32::default();
        Ok(())
    }
}

/// A bidirectional real plan bound to one exclusive execution resource.
///
/// Both directions reuse the engine's DMA buffer. For N real samples
/// the spectrum needs N/2 + 1 complex bins, or N + 2 integer words.
#[derive(Debug)]
pub struct PackedRealEngine<'a, P, E> {
    plan: RealFft<P>,
    engine: &'a mut E,
}

impl<'a, P: Copy, E: Engine<P>> PackedRealEngine<'a, P, E> {
    /// Check the engine's storage without starting a job.
    ///
    /// # Errors
    ///
    /// Returns an error if the driver cannot lend its buffer or if the
    /// full spectrum, including Nyquist, would exceed its capacity.
    pub fn new(plan: RealFft<P>, engine: &'a mut E) -> Result<Self, Error<E::Error>> {
        let words = engine.words().map_err(Error::Engine)?.len();
        if !plan.fits_storage(words) {
            return Err(Error::Storage);
        }
        Ok(Self { plan, engine })
    }
}

impl<P: Copy, E: Engine<P>> PackedRealFft for PackedRealEngine<'_, P, E> {
    type Error = Error<E::Error>;

    fn bins_len(&self) -> usize {
        self.plan.bins_len()
    }

    fn forward_packed(&mut self, bins: &mut [Complex32]) -> Result<(), Self::Error> {
        self.plan.forward_packed(self.engine, bins)
    }

    fn inverse_packed(&mut self, bins: &mut [Complex32]) -> Result<(), Self::Error> {
        self.plan.inverse_packed(self.engine, bins)
    }
}

// Exercise both constructors, including missing one-way schedules. A token
// can disagree with the request in length, kind, or direction.
#[cfg(kani)]
#[kani::proof]
fn hardware_plan_footprints() {
    let n: usize = kani::any();
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Command(usize, bool, bool);
    impl Configuration for Command {
        fn points(&self) -> usize {
            self.0
        }
        fn is_real(&self) -> bool {
            self.1
        }
        fn is_inverse(&self) -> bool {
            self.2
        }
    }
    // The selector may ignore every argument, including direction.
    let arbitrary =
        || kani::any::<bool>().then_some(Command(kani::any(), kani::any(), kani::any()));
    let forward = arbitrary();
    let backward = arbitrary();
    let configure = |_: usize, inverse: bool| if inverse { backward } else { forward };
    let words: usize = kani::any();
    let real = RealFft::new(n, configure);
    let valid = (20..=2048).contains(&n) && n % 2 == 0;
    assert!(
        real.is_some()
            == (valid
                && forward == Some(Command(n, true, false))
                && backward == Some(Command(n, true, true)))
    );
    if let Some(plan) = real {
        assert!(plan.len() == n && plan.bins_len() == n / 2 + 1);
        assert!(
            plan.forward.plan == Command(n, true, false)
                && plan.inverse.plan == Command(n, true, true)
        );
        assert!(plan.forward.words == n + 2 && plan.inverse.words == n + 2);
        assert!(plan.fits_storage(words) == (words >= n + 2));
        kani::cover!(words == n + 2, "exact real storage");
        kani::cover!(words == n + 1, "one lane short of Nyquist");
        kani::cover!(n == 2048, "largest real job");
    }

    let inverse: bool = kani::any();
    let direction = if inverse {
        FftDirection::Inverse
    } else {
        FftDirection::Forward
    };
    let complex = ComplexFft::new(n, direction, configure);
    let available = configure(n, inverse) == Some(Command(n, false, inverse));
    assert!(complex.is_some() == ((10..=2048).contains(&n) && available));
    if let Some(plan) = complex {
        assert!(plan.fft_direction() == direction && plan.job.plan == Command(n, false, inverse));
        assert!(plan.len() == n && plan.job.words == 2 * n);
        assert!(plan.fits_storage(words) == (words >= 2 * n));
        kani::cover!(words == 2 * n, "exact complex storage");
        kani::cover!(words == 2 * n - 1, "last imaginary lane missing");
        kani::cover!(words == 2 * n + 1, "odd capacity with one spare lane");
        kani::cover!(n == 2048 && inverse, "largest complex inverse");
    }
    kani::cover!(
        n == usize::MAX && real.is_none() && complex.is_none(),
        "unrepresentable footprints"
    );
    kani::cover!(
        n == 960 && forward.is_none() && backward == Some(Command(n, true, true)),
        "one-way real schedule"
    );
    kani::cover!(
        n == 10 && inverse && backward.is_none(),
        "missing complex inverse"
    );
    kani::cover!(
        valid && forward == Some(Command(n, false, false)),
        "complex command for real request"
    );
    kani::cover!(
        valid && backward == Some(Command(n, true, false)),
        "forward command for inverse request"
    );
}

#[cfg(test)]
mod tests {
    use super::quantize;

    #[test]
    fn nearest_even_through_the_exact_integer_limit() {
        // Include the floats immediately adjacent to a tie, the last
        // half-integer, and both boundaries of the unit-spacing octave.
        for (sample, integer) in [
            (0.0, 0),
            (f32::from_bits(0x3eff_ffff), 0),
            (0.5, 0),
            (f32::from_bits(0x3f00_0001), 1),
            (1.5, 2),
            (2.5, 2),
            (8_388_607.5, 8_388_608),
            (8_388_608.0, 8_388_608),
            (8_388_609.0, 8_388_609),
            (16_777_215.0, 16_777_215),
            (16_777_216.0, 16_777_216),
        ] {
            assert_eq!(quantize(sample), integer);
            assert_eq!(quantize(-sample), -integer);
        }
    }
}
