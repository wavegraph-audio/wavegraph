//! Button bindings for controllers with binary lamps.
//!
//! Build a fresh set of bindings from the current application state.
//! Registration accepts input and lights the label by default. An
//! indicator can explicitly show a state such as an empty cue slot.
//! Neither the dark phase of a blink nor an unlit indicator drops input.

/// Blink frequencies shared by both decks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rate {
    /// Two complete cycles per second.
    Slow,
    /// Four complete cycles per second.
    Fast,
}

/// The lamp request of a registered button.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Animation {
    /// Steady light while available.
    Steady,
    /// Follow the common clock, including on buttons registered mid-cycle.
    Blink(Rate),
    /// Reflect a host value, such as whether a cue is stored.
    Indicator(bool),
}

impl Animation {
    /// Blink without changing the binding.
    pub fn blink(&mut self, rate: Rate) {
        *self = Self::Blink(rate);
    }
}

/// An input binding and its lamp request. The default is unbound.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Button(Option<Animation>);

impl Button {
    /// Enable input with a steady light. Optionally request a blink.
    pub fn register(&mut self) -> &mut Animation {
        self.0.insert(Animation::Steady)
    }

    /// Enable input with a lamp that reports the given application state.
    /// For example, an empty pad can still accept a new cue.
    pub fn indicate(&mut self, active: bool) {
        self.0 = Some(Animation::Indicator(active));
    }

    /// Remove the binding and extinguish the lamp.
    pub fn unregister(&mut self) {
        self.0 = None;
    }

    /// Does this button accept a press?
    #[must_use]
    pub const fn available(self) -> bool {
        self.0.is_some()
    }

    /// Inspect the current request, or `None` for an unbound button.
    #[must_use]
    pub const fn animation(self) -> Option<Animation> {
        self.0
    }

    /// Sample the lamp at a shared clock in hundredths of a second.
    #[must_use]
    pub const fn lit(self, ticks: u32) -> bool {
        // At 100 Hz the periods are 50 and 25 ticks. Give the odd
        // tick to the lit half so the fast pattern never drifts.
        match self.0 {
            None => false,
            Some(Animation::Steady) => true,
            Some(Animation::Indicator(active)) => active,
            Some(Animation::Blink(Rate::Slow)) => ticks % 50 < 25,
            Some(Animation::Blink(Rate::Fast)) => ticks % 25 < 13,
        }
    }
}
