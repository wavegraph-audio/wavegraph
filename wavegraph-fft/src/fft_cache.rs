use alloc::sync::Arc;

use crate::FftDirection;

// Only planning needs a map. Keep the host's hash table and use ordered
// length keys on targets without a system source of hash seeds.
#[cfg(not(feature = "std"))]
pub(crate) use alloc::collections::BTreeMap as PlanMap;
#[cfg(feature = "std")]
pub(crate) use std::collections::HashMap as PlanMap;

pub(crate) struct FftCache<T> {
    forward_cache: PlanMap<usize, crate::SharedFft<T>>,
    inverse_cache: PlanMap<usize, crate::SharedFft<T>>,
}
impl<T> FftCache<T> {
    pub fn new() -> Self {
        Self {
            forward_cache: PlanMap::new(),
            inverse_cache: PlanMap::new(),
        }
    }
    #[cfg(all(target_arch = "x86_64", feature = "avx"))]
    pub fn contains_fft(&self, len: usize, direction: FftDirection) -> bool {
        match direction {
            FftDirection::Forward => self.forward_cache.contains_key(&len),
            FftDirection::Inverse => self.inverse_cache.contains_key(&len),
        }
    }
    pub fn get(&self, len: usize, direction: FftDirection) -> Option<crate::SharedFft<T>> {
        match direction {
            FftDirection::Forward => self.forward_cache.get(&len),
            FftDirection::Inverse => self.inverse_cache.get(&len),
        }
        .map(Arc::clone)
    }
    pub fn insert(&mut self, fft: &crate::SharedFft<T>) {
        let cloned = Arc::clone(fft);
        let len = cloned.len();

        match cloned.fft_direction() {
            FftDirection::Forward => self.forward_cache.insert(len, cloned),
            FftDirection::Inverse => self.inverse_cache.insert(len, cloned),
        };
    }
}
