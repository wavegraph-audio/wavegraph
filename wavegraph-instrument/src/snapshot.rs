//! Typed readback across the render/UI boundary.
use alloc::{boxed::Box, vec::Vec};
use core::{any::Any, fmt};
use wavegraph_core::parameter::State;

/// An instrument's copyable control state. Saving runs on the editor thread.
pub trait Sound: Copy + fmt::Debug + PartialEq + Send + Sync + 'static {
    /// Sounding value of an authored faceplate control, in native units.
    fn value(&self, id: u16) -> Option<f32>;
    /// Read a parameter without claiming it. Instruments with automation
    /// ownership override this to include the underlying editable value.
    fn state(&self, id: u16) -> Option<State> {
        self.value(id).map(State::program)
    }
    /// Versioned sound accepted by the instrument's restore method. Use the editable base
    /// when a playing clip temporarily owns a control.
    fn save(&self) -> Vec<u8>;
}

trait Stored: Any + fmt::Debug + Send + Sync {
    fn boxed(&self) -> Box<dyn Stored>;
    fn copy_to(&self, target: &mut dyn Stored) -> bool;
    fn equals(&self, other: &dyn Stored) -> bool;
    fn value(&self, id: u16) -> Option<f32>;
    fn state(&self, id: u16) -> Option<State>;
    fn save(&self) -> Vec<u8>;
}

impl<T: Sound> Stored for T {
    fn boxed(&self) -> Box<dyn Stored> {
        Box::new(*self)
    }
    fn copy_to(&self, target: &mut dyn Stored) -> bool {
        if let Some(out) = <dyn Any>::downcast_mut::<T>(target) {
            *out = *self;
            true
        } else {
            false
        }
    }
    fn equals(&self, other: &dyn Stored) -> bool {
        <dyn Any>::downcast_ref::<T>(other) == Some(self)
    }
    fn value(&self, id: u16) -> Option<f32> {
        Sound::value(self, id)
    }
    fn state(&self, id: u16) -> Option<State> {
        Sound::state(self, id)
    }
    fn save(&self) -> Vec<u8> {
        Sound::save(self)
    }
}

/// Reusable storage for one instance's control state. Hosts prime each
/// observation buffer during setup and update it in place during playback.
#[derive(Debug, Default)]
pub struct Snapshot(Option<Box<dyn Stored>>);

impl Snapshot {
    /// Store an instrument's concrete state, allocating only on first capture.
    ///
    /// # Panics
    /// An instance must supply the same sound type on every capture.
    pub fn store<T: Sound>(&mut self, state: T) {
        match &mut self.0 {
            Some(target) => assert!(
                state.copy_to(target.as_mut()),
                "instrument sound type changed"
            ),
            None => self.0 = Some(Box::new(state)),
        }
    }
    /// Borrow typed controls when the caller knows the instrument.
    #[must_use]
    pub fn get<T: Sound>(&self) -> Option<&T> {
        <dyn Any>::downcast_ref(self.0.as_deref()?)
    }
    /// Read the current faceplate value without editing it.
    #[must_use]
    pub fn value(&self, id: u16) -> Option<f32> {
        self.0.as_ref()?.value(id)
    }
    /// Inspect the editable base, sounding value, and current owner together.
    #[must_use]
    pub fn state(&self, id: u16) -> Option<State> {
        self.0.as_ref()?.state(id)
    }
    /// Export persistent sound data on the control thread.
    #[must_use]
    pub fn save(&self) -> Vec<u8> {
        self.0.as_ref().map_or_else(Vec::new, |s| s.save())
    }
}

impl Clone for Snapshot {
    fn clone(&self) -> Self {
        Self(self.0.as_ref().map(|s| s.boxed()))
    }
    fn clone_from(&mut self, source: &Self) {
        if let (Some(from), Some(to)) = (&source.0, &mut self.0)
            && from.copy_to(to.as_mut())
        {
            return;
        }
        *self = source.clone();
    }
}
impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.equals(b.as_ref()),
            (None, None) => true,
            _ => false,
        }
    }
}
