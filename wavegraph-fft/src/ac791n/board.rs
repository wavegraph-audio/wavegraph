//! FM-1 ownership and planning for the AC791N transform engine.

use super::{ComplexFft, Engine, RealFft};
use crate::FftDirection;
use core::num::NonZeroU32;
use fm1::fft::{Error as DriverError, Fft, Plan};

impl super::Configuration for Plan {
    fn points(&self) -> usize {
        self.len()
    }
    fn is_real(&self) -> bool {
        Plan::is_real(self)
    }
    fn is_inverse(&self) -> bool {
        Plan::is_inverse(self)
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

/// One claimed FM-1 FFT engine shared sequentially by independent plans.
///
/// The driver retains exclusive ownership of its DMA buffer after a timeout.
/// Subsequent attempts to use it report a poisoned engine until reset.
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
    pub fn plan_real(&self, n: usize) -> Result<RealFft<Plan>, PlanError> {
        let fft = RealFft::new(n, Plan::real).ok_or(PlanError::Unsupported)?;
        // Both directions share the same N + 2 word footprint.
        if fft.forward.words > WORDS {
            return Err(PlanError::Storage);
        }
        Ok(fft)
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
    ) -> Result<ComplexFft<Plan>, PlanError> {
        let fft = ComplexFft::new(n, direction, Plan::complex).ok_or(PlanError::Unsupported)?;
        if fft.job.words > WORDS {
            return Err(PlanError::Storage);
        }
        Ok(fft)
    }
}

impl<const WORDS: usize> Engine<Plan> for Fm1Engine<WORDS> {
    type Error = DriverError;

    fn words(&mut self) -> Result<&mut [i32], Self::Error> {
        self.driver.words()
    }

    fn run(&mut self, plan: Plan) -> Result<(), Self::Error> {
        self.driver.run(plan, self.polls.get())
    }
}
