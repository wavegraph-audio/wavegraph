//! Select a transform once, then reuse its tables and FFT plans.
//!
//! The cutoffs follow the [RustDCT 0.7.1 planner](https://github.com/ejmahler/rust_dct/blob/f13431b2adefe172f38f9dbbde51f2e86a0b6f2c/src/plan.rs).
//! They are starting points for benchmarking on a particular CPU.

use alloc::sync::Arc;
#[cfg(feature = "mdct")]
use alloc::vec::Vec;
use core::fmt;

use super::algorithm::{type2and3_butterflies::*, *};
use super::{
    Dct1, Dct5, Dct6And7, Dct8, DctNum, Dst1, Dst5, Dst6And7, Dst8, TransformType2And3,
    TransformType4, direct::Direct,
};
use crate::{FftPlanner, TransformError, fft_cache::PlanMap};

/// Builds reusable cosine and sine transforms for a given sample type.
///
/// Types II and III share a plan across both bases, as do the two type-IV
/// transforms. Drop the planner when all lengths have been prepared. Plans
/// own their inner transforms, so their use does not borrow the planner.
///
/// ```
/// use wavegraph_fft::dct::DctPlanner;
///
/// let mut planner = DctPlanner::<f32>::new();
/// let plan = planner.plan_dct2(32)?;
/// let mut work = vec![0.0; plan.get_scratch_len()];
/// let mut samples = [1.0; 32];
/// plan.process_dct2_with_scratch(&mut samples, &mut work)?;
/// plan.process_dct3_with_scratch(&mut samples, &mut work)?;
/// assert!(samples.iter().all(|&x| (x / 16.0 - 1.0).abs() < 1e-5));
/// # Ok::<(), wavegraph_fft::TransformError>(())
/// ```
pub struct DctPlanner<T: DctNum> {
    fft: FftPlanner<T>,
    dct1: PlanMap<usize, Arc<dyn Dct1<T> + Send + Sync>>,
    dst1: PlanMap<usize, Arc<dyn Dst1<T> + Send + Sync>>,
    type23: PlanMap<usize, Arc<dyn TransformType2And3<T> + Send + Sync>>,
    type4: PlanMap<usize, Arc<dyn TransformType4<T> + Send + Sync>>,
    // Direct transforms share the cosine table whenever their periods
    // agree. Keep the concrete plan until a caller selects a basis.
    minus_one: PlanMap<usize, Arc<Direct<T, -1>>>,
    plus_one: PlanMap<usize, Arc<Direct<T, 1>>>,
    dst67: PlanMap<usize, Arc<dyn Dst6And7<T> + Send + Sync>>,
}

impl<T: DctNum> fmt::Debug for DctPlanner<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DctPlanner")
            .field("fft", &self.fft)
            .finish_non_exhaustive()
    }
}

impl<T: DctNum> Default for DctPlanner<T> {
    fn default() -> Self {
        Self::new()
    }
}

// Building a split-radix plan can add smaller plans to the same map.
// End the lookup borrow before recursing, then publish the finished plan.
macro_rules! cached {
    ($planner:ident, $cache:ident, $len:ident) => {
        cached!($planner, $cache, $len, Direct<T, _>, Arc::new(Direct::new($len)?))
    };
    ($planner:ident, $cache:ident, $len:ident, $kind:ty, $build:expr) => {{
        if $len == 0 {
            return Err(TransformError::InvalidLength);
        }
        super::storage::<T>($len)?;
        if let Some(existing) = $planner.$cache.get(&$len) {
            return Ok(existing.clone());
        }
        let plan: Arc<$kind> = $build;
        $planner.$cache.insert($len, Arc::clone(&plan));
        Ok(plan)
    }};
}

impl<T: DctNum> DctPlanner<T> {
    /// Creates an empty planner using the enabled FFT backends.
    #[must_use]
    pub fn new() -> Self {
        Self::with_fft_planner(FftPlanner::new())
    }

    /// Takes ownership of an FFT planner, preserving its existing plans.
    #[must_use]
    pub fn with_fft_planner(fft: FftPlanner<T>) -> Self {
        Self {
            fft,
            dct1: PlanMap::new(),
            dst1: PlanMap::new(),
            type23: PlanMap::new(),
            type4: PlanMap::new(),
            minus_one: PlanMap::new(),
            plus_one: PlanMap::new(),
            dst67: PlanMap::new(),
        }
    }

    /// Plans a DCT-I using an even extension of the interior samples.
    ///
    /// # Errors
    ///
    /// Returns an error for fewer than two samples or an unrepresentable extension.
    pub fn plan_dct1(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn Dct1<T> + Send + Sync>, TransformError> {
        if len < 2 {
            return Err(TransformError::InvalidLength);
        }
        cached!(
            self,
            dct1,
            len,
            dyn Dct1<T> + Send + Sync,
            if len < 10 {
                Arc::new(Direct::new(len)?)
            } else {
                let period = len
                    .checked_sub(1)
                    .and_then(|n| n.checked_mul(2))
                    .ok_or(TransformError::SizeOverflow)?;
                Arc::new(Dct1ConvertToFft::new(self.fft.plan_fft_forward(period)?)?)
            }
        )
    }

    /// Plans a DST-I with a zero at each end of the odd extension.
    ///
    /// # Errors
    ///
    /// Returns an error for zero samples or an unrepresentable extension.
    pub fn plan_dst1(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn Dst1<T> + Send + Sync>, TransformError> {
        cached!(
            self,
            dst1,
            len,
            dyn Dst1<T> + Send + Sync,
            if len < 25 {
                Arc::new(Direct::new(len)?)
            } else {
                let period = len
                    .checked_add(1)
                    .and_then(|n| n.checked_mul(2))
                    .ok_or(TransformError::SizeOverflow)?;
                Arc::new(Dst1ConvertToFft::new(self.fft.plan_fft_forward(period)?)?)
            }
        )
    }

    /// Plans a DCT-II and its related type-II and type-III transforms.
    ///
    /// # Errors
    ///
    /// Returns an error for zero samples or unrepresentable table sizes.
    pub fn plan_dct2(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn TransformType2And3<T> + Send + Sync>, TransformError> {
        cached!(
            self,
            type23,
            len,
            dyn TransformType2And3<T> + Send + Sync,
            match len {
                2 => Arc::new(Type2And3Butterfly2::new()),
                3 => Arc::new(Type2And3Butterfly3::new()),
                4 => Arc::new(Type2And3Butterfly4::new()),
                8 => Arc::new(Type2And3Butterfly8::new()),
                16 => Arc::new(Type2And3Butterfly16::new()),
                // Split only when the two smaller lengths terminate at butterflies.
                n if n > 16 && n.is_power_of_two() => {
                    let half = self.plan_dct2(n / 2)?;
                    let quarter = self.plan_dct2(n / 4)?;
                    Arc::new(Type2And3SplitRadix::new(half, quarter)?)
                }
                _ => Arc::new(Type2And3ConvertToFft::new(self.fft.plan_fft_forward(len)?)?),
            }
        )
    }

    /// Plans DCT-III, the inverse partner of [`Self::plan_dct2`].
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dct3(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn TransformType2And3<T> + Send + Sync>, TransformError> {
        self.plan_dct2(len)
    }

    /// Plans DST-II using the shared type-II/III kernels.
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dst2(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn TransformType2And3<T> + Send + Sync>, TransformError> {
        self.plan_dct2(len)
    }

    /// Plans DST-III, the inverse partner of [`Self::plan_dst2`].
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dst3(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn TransformType2And3<T> + Send + Sync>, TransformError> {
        self.plan_dct2(len)
    }

    /// Plans DCT-IV and DST-IV. An even length reduces to two half-length
    /// type-III transforms. Odd lengths use one FFT of the original size.
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dct4(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn TransformType4<T> + Send + Sync>, TransformError> {
        cached!(
            self,
            type4,
            len,
            dyn TransformType4<T> + Send + Sync,
            match len {
                1..=5 => Arc::new(Direct::new(len)?),
                n if n.is_multiple_of(2) =>
                    Arc::new(Type4ConvertToType3Even::new(self.plan_dct3(n / 2)?)?),
                _ => Arc::new(Type4ConvertToFftOdd::new(self.fft.plan_fft_forward(len)?)?),
            }
        )
    }

    /// Plans DST-IV using the shared type-IV kernels.
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dst4(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn TransformType4<T> + Send + Sync>, TransformError> {
        self.plan_dct4(len)
    }

    /// Plans DCT-V with a half-weighted first sample.
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dct5(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn Dct5<T> + Send + Sync>, TransformError> {
        cached!(self, minus_one, len)
    }

    /// Plans DST-V on the odd period 2N + 1.
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dst5(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn Dst5<T> + Send + Sync>, TransformError> {
        cached!(self, plus_one, len)
    }

    /// Plans DCT-VI and DCT-VII on the odd period 2N - 1.
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dct6(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn Dct6And7<T> + Send + Sync>, TransformError> {
        cached!(self, minus_one, len)
    }

    /// Plans DCT-VII, the inverse partner of [`Self::plan_dct6`].
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dct7(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn Dct6And7<T> + Send + Sync>, TransformError> {
        self.plan_dct6(len)
    }

    /// Plans DST-VI and DST-VII on the odd period 2N + 1.
    ///
    /// # Errors
    ///
    /// Returns an error for zero samples or an unrepresentable extension.
    pub fn plan_dst6(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn Dst6And7<T> + Send + Sync>, TransformError> {
        if len < 45 {
            return cached!(self, plus_one, len);
        }
        cached!(self, dst67, len, dyn Dst6And7<T> + Send + Sync, {
            let period = len
                .checked_mul(2)
                .and_then(|n| n.checked_add(1))
                .ok_or(TransformError::SizeOverflow)?;
            Arc::new(Dst6And7ConvertToFft::new(
                self.fft.plan_fft_forward(period)?,
            )?)
        })
    }

    /// Plans DST-VII, the inverse partner of [`Self::plan_dst6`].
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dst7(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn Dst6And7<T> + Send + Sync>, TransformError> {
        self.plan_dst6(len)
    }

    /// Plans DCT-VIII with half offsets on the period 2N + 1.
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dct8(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn Dct8<T> + Send + Sync>, TransformError> {
        cached!(self, plus_one, len)
    }

    /// Plans DST-VIII with half offsets on the period 2N - 1.
    ///
    /// # Errors
    ///
    /// Rejects zero length or unrepresentable storage and propagates planning errors.
    pub fn plan_dst8(
        &mut self,
        len: usize,
    ) -> Result<Arc<dyn Dst8<T> + Send + Sync>, TransformError> {
        cached!(self, minus_one, len)
    }

    /// Plans a windowed transform of 2N real samples into N coefficients.
    /// The window function receives 2N, and each call owns its window.
    /// Only the inner DCT-IV is shared between plans of equal length.
    ///
    /// # Errors
    ///
    /// Returns an error for zero or odd N, invalid window lengths, or length overflow.
    #[cfg(feature = "mdct")]
    pub fn plan_mdct(
        &mut self,
        len: usize,
        window: impl FnOnce(usize) -> Result<Vec<T>, TransformError>,
    ) -> Result<Arc<dyn crate::mdct::Mdct<T> + Send + Sync>, TransformError> {
        crate::mdct::window_len::<T>(len)?;
        Ok(Arc::new(crate::mdct::MdctViaDct4::new(
            self.plan_dct4(len)?,
            window,
        )?))
    }
}
