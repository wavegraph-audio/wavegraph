//! FM-1 ownership and planning for the AC791N transform engine.
//!
//! Enable the `fft` feature. Claim one buffer large enough for the
//! largest plan. For example, 128 real samples need 65 complex bins.
//! The same driver can then execute independent plans one at a time.
//!
//! ```no_run
//! use core::num::NonZeroU32;
//! use fm1::fft::Storage;
//! use wavegraph_fft::num_complex::Complex32;
//! use wavegraph_fm1_core::fft::Fm1Engine;
//!
//! # fn analyze(board: &fm1::Board, polls: NonZeroU32) {
//! static DMA: Storage<130> = Storage::new();
//! let driver = board.take_fft(&DMA).expect("exclusive FFT claim");
//! let mut engine = Fm1Engine::new(driver, polls);
//! let fft = engine.plan_real(128).expect("supported schedule");
//! let mut data = [Complex32::default(); 65];
//! data[0].re = 1.0;
//! fft.forward_packed(&mut engine, &mut data).expect("FFT completion");
//! # }
//! ```
//!
//! Pass a [`ForwardEngine`](wavegraph_fft::ac791n::ForwardEngine) to
//! `AacFrameDecoder::with_fft` to offload both long and short windows.
//! This resource borrows the engine. Other consumers can use it after
//! the borrow ends.
//!
//! ```no_run
//! use wavegraph_fft::{FftDirection::Forward, ForwardFft, ac791n::ForwardEngine};
//! use wavegraph_fm1_core::fft::Fm1Engine;
//!
//! # fn prepare(engine: &mut Fm1Engine<1024>) {
//! let plans = [
//!     engine.plan_complex(512, Forward).expect("long FFT"),
//!     engine.plan_complex(64, Forward).expect("short FFT"),
//! ];
//! let fft = ForwardEngine::new(&plans, engine).expect("ready engine");
//! assert!(fft.supports(512) && fft.supports(64));
//! # }
//! ```
//!
//! The handle moves into a [renderer](crate::Render) like any other
//! owned resource. A timeout poisons the driver. The BSP retains its
//! DMA allocation until reset and rejects further calls to [`Engine::words`].

#![forbid(unsafe_code)]

use core::{fmt, num::NonZeroU32};
use fm1::fft::{Error as DriverError, Fft, Plan};
use wavegraph_fft::{
    FftDirection,
    ac791n::{ComplexFft, Configuration, Engine, RealFft},
};

/// A checked BSP command. The descriptor and DMA words stay with the engine.
#[derive(Clone, Copy, Debug)]
#[repr(transparent)]
pub struct Fm1Plan(Plan);

impl Fm1Plan {
    /// Wrap a BSP command, including a schedule selected at compile time.
    #[must_use]
    pub const fn new(plan: Plan) -> Self {
        Self(plan)
    }
}

impl Configuration for Fm1Plan {
    fn points(&self) -> usize {
        self.0.len()
    }
    fn is_real(&self) -> bool {
        self.0.is_real()
    }
    fn is_inverse(&self) -> bool {
        self.0.is_inverse()
    }
}

/// Why a hardware plan could not be prepared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanError {
    /// At least one required direction lacks a hardware schedule.
    Unsupported,
    /// The claimed DMA allocation cannot hold this transform.
    Storage,
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "missing AC791N FFT schedule",
            Self::Storage => "insufficient FFT DMA storage",
        })
    }
}

impl core::error::Error for PlanError {}

// Planning needs the claimed capacity, but never touches DMA or registers.
fn real(n: usize, words: usize) -> Result<RealFft<Fm1Plan>, PlanError> {
    let fft = RealFft::new(n, |len, inverse| Plan::real(len, inverse).map(Fm1Plan))
        .ok_or(PlanError::Unsupported)?;
    fft.fits_storage(words)
        .then_some(fft)
        .ok_or(PlanError::Storage)
}

fn complex(
    n: usize,
    direction: FftDirection,
    words: usize,
) -> Result<ComplexFft<Fm1Plan>, PlanError> {
    let fft = ComplexFft::new(n, direction, |len, inverse| {
        Plan::complex(len, inverse).map(Fm1Plan)
    })
    .ok_or(PlanError::Unsupported)?;
    fft.fits_storage(words)
        .then_some(fft)
        .ok_or(PlanError::Storage)
}

/// One claimed FM-1 FFT engine shared sequentially by independent plans.
///
/// A DMA slice cannot remain live across a job submission.
///
/// ```compile_fail,E0499
/// use wavegraph_fm1_core::fft::{Fm1Engine, Fm1Plan};
/// use wavegraph_fft::ac791n::Engine;
/// fn submit(engine: &mut Fm1Engine<130>, command: Fm1Plan) {
///     let words = engine.words().expect("available storage");
///     engine.run(command).expect("completed");
///     words[0] = 0;
/// }
/// ```
#[derive(Debug)]
pub struct Fm1Engine<const WORDS: usize> {
    driver: Fft<WORDS>,
    polls: NonZeroU32,
}

impl<const WORDS: usize> Fm1Engine<WORDS> {
    /// Take ownership of the handle and limit completion polls per job.
    #[must_use]
    pub const fn new(driver: Fft<WORDS>, polls: NonZeroU32) -> Self {
        Self { driver, polls }
    }

    /// Prepare both directions. The plan retains no borrow of the engine.
    ///
    /// # Errors
    ///
    /// Returns a planning error for a missing schedule or insufficient storage.
    pub fn plan_real(&self, n: usize) -> Result<RealFft<Fm1Plan>, PlanError> {
        real(n, WORDS)
    }

    /// Prepare one direction of a complex transform.
    ///
    /// # Errors
    ///
    /// Returns a planning error for a missing schedule or insufficient storage.
    pub fn plan_complex(
        &self,
        n: usize,
        direction: FftDirection,
    ) -> Result<ComplexFft<Fm1Plan>, PlanError> {
        complex(n, direction, WORDS)
    }
}

impl<const WORDS: usize> Engine<Fm1Plan> for Fm1Engine<WORDS> {
    type Error = DriverError;

    fn words(&mut self) -> Result<&mut [i32], Self::Error> {
        self.driver.words()
    }

    fn run(&mut self, plan: Fm1Plan) -> Result<(), Self::Error> {
        self.driver.run(plan.0, self.polls.get())
    }
}

// Compare the adapter's exact decision with the BSP's two command tables
// and descriptor footprints. Planning performs no device access.
#[cfg(kani)]
#[kani::proof]
fn plans_match_driver() {
    let n = kani::any::<usize>();
    let words = kani::any::<usize>();
    let inverse = kani::any::<bool>();
    let direction = if inverse {
        FftDirection::Inverse
    } else {
        FftDirection::Forward
    };
    let expected = |command: Option<Plan>| match command {
        None => Some(PlanError::Unsupported),
        Some(plan) if plan.words() > words => Some(PlanError::Storage),
        Some(_) => None,
    };
    let c = complex(n, direction, words).err();
    assert_eq!(c, expected(Plan::complex(n, inverse)));
    let r = real(n, words).err();
    assert_eq!(r, expected(Plan::real(n, false).and(Plan::real(n, true))));
    kani::cover!(
        n == 10 && inverse && c == Some(PlanError::Unsupported),
        "missing complex inverse"
    );
    kani::cover!(
        n == 960 && r == Some(PlanError::Unsupported),
        "missing real forward"
    );
    kani::cover!(
        n == 1024 && words == 1025 && r == Some(PlanError::Storage),
        "short by one lane"
    );
    kani::cover!(n == 1024 && words == 1026 && r.is_none(), "DJFM allocation");
    kani::cover!(
        n == 512 && !inverse && words == 1024 && c.is_none(),
        "AAC allocation"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use FftDirection::{Forward, Inverse};

    #[test]
    fn engine_can_move_to_the_worker() {
        fn worker_resource<T: Send + 'static>() {}
        worker_resource::<Fm1Engine<1026>>();
    }

    #[test]
    fn planning_matches_bsp_schedules_and_lane_counts() {
        for n in (0..=2049).chain([usize::MAX]) {
            for (inverse, direction) in [(false, Forward), (true, Inverse)] {
                if let Some(plan) = Plan::complex(n, inverse) {
                    let words = plan.words();
                    assert!(complex(n, direction, words).is_ok());
                    assert!(complex(n, direction, words.saturating_add(1)).is_ok());
                    assert_eq!(
                        complex(n, direction, words.saturating_sub(1)).err(),
                        Some(PlanError::Storage)
                    );
                } else {
                    assert_eq!(
                        complex(n, direction, usize::MAX).err(),
                        Some(PlanError::Unsupported)
                    );
                }
            }
            if let (Some(fwd), Some(inv)) = (Plan::real(n, false), Plan::real(n, true)) {
                let words = fwd.words();
                assert_eq!(words, inv.words());
                assert!(real(n, words).is_ok());
                assert!(real(n, words.saturating_add(1)).is_ok());
                assert_eq!(
                    real(n, words.saturating_sub(1)).err(),
                    Some(PlanError::Storage)
                );
            } else {
                assert_eq!(real(n, usize::MAX).err(), Some(PlanError::Unsupported));
            }
        }
    }

    #[test]
    fn one_way_schedules_remain_excluded() {
        assert!(complex(10, Forward, 20).is_ok());
        assert_eq!(complex(10, Inverse, 20).err(), Some(PlanError::Unsupported));
        assert!(Plan::real(960, true).is_some());
        assert_eq!(real(960, 962).err(), Some(PlanError::Unsupported));
    }
}
