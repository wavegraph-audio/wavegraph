//! Typed addresses for parameters owned by patch entities.
//!
//! A host can associate control bindings, modulation routes, and automation
//! with these addresses without changing the message vocabulary of a process.
//! The entity identity is host-defined: include a generation when recycling
//! an entity slot so a binding cannot address its replacement.

/// An instrument or other patch entity's parameter.
///
/// The parameter type identifies a control within its owner, not a physical
/// encoder, MIDI controller, or message port. Hosts resolve the address to
/// their existing typed, frame-timed messages.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ParameterRef<E, P> {
    /// Host-defined identity of the owning entity.
    pub entity: E,
    /// Parameter identity within that entity.
    pub parameter: P,
}

/// Instrument-owned description of a public parameter, independent of the
/// panel layout, host, and transport. IDs and keys are stable within a kind.
#[derive(Clone, Copy, Debug)]
pub struct Descriptor {
    /// Native ID used by snapshots, saved sounds, and targeted edits.
    pub id: u16,
    /// Machine-readable name, for example `kick_decay`.
    pub key: &'static str,
    /// Human-readable control legend.
    pub label: &'static str,
    /// Unit of native values, or the empty string for unitless values.
    pub unit: &'static str,
    /// Inclusive lower bound for edits.
    pub min: f32,
    /// Inclusive upper bound for edits.
    pub max: f32,
    /// Only integral values are valid, including for choices.
    pub integer: bool,
    /// Names for consecutive values starting at zero. Empty for numbers.
    pub choices: &'static [&'static str],
    /// MIDI controllers which affect this parameter, including shared
    /// controllers. A controller may appear in more than one descriptor.
    pub ccs: &'static [u8],
    /// Convert a seven-bit position on any of these controllers into native
    /// units without applying an edit or claiming automation ownership.
    pub from_midi: fn(u8) -> f32,
    /// A host may query the current value.
    pub readable: bool,
    /// A host may submit a native edit.
    pub writable: bool,
    /// A host may subscribe to changes.
    pub watchable: bool,
}

impl Descriptor {
    /// A seven-bit control whose stable ID was originally allocated from its
    /// controller number. Override individual fields for native scales,
    /// independent IDs, linked controllers, or restricted operations.
    #[must_use]
    pub const fn controller<const CC: u8>(key: &'static str, label: &'static str) -> Self {
        Self {
            id: CC as u16,
            key,
            label,
            unit: "",
            min: 0.,
            max: 127.,
            integer: true,
            choices: &[],
            ccs: &[CC],
            from_midi: |v| f32::from(v.min(127)),
            readable: true,
            writable: true,
            watchable: true,
        }
    }

    /// Check the native domain without rounding, clamping, or testing access.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "Exact integer round trip below 2^23. Larger finite f32 values are integral."
    )]
    pub fn accepts(&self, value: f32) -> bool {
        // Avoid requiring a floating point remainder routine on bare-metal targets.
        value.is_finite()
            && (self.min..=self.max).contains(&value)
            && ((!self.integer && self.choices.is_empty())
                || value.abs() >= 8_388_608.
                || (value as i32) as f32 == value)
    }
}

/// Which setting supplies the current value of a parameter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParameterOwner {
    /// The editable program supplies the value and accepts incoming automation.
    Program,
    /// The editable program supplies the value. A manual claim suppresses this clip's automation.
    Manual,
    /// The current clip supplies a seven-bit control value.
    Clip,
}

/// Readback of one parameter at an applied audio block boundary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    /// Value retained in the editable program.
    pub base: f32,
    /// Value supplied to the voice, including any active automation.
    pub effective: f32,
    /// Source of the effective value.
    pub owner: ParameterOwner,
}

impl State {
    /// A parameter with no separate automation layer.
    #[must_use]
    pub const fn program(value: f32) -> Self {
        Self {
            base: value,
            effective: value,
            owner: ParameterOwner::Program,
        }
    }
}

/// How a host treats a live edit during a clip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManualPolicy {
    /// Give the performer this parameter until the host releases the clip.
    TakeOver,
    /// Edit the underlying program while letting an active automation lane sound.
    RetainBase,
}

impl ManualPolicy {
    /// Whether an edit of the base program should also reach the DSP now.
    #[must_use]
    pub const fn permits_edit(self, owner: ParameterOwner) -> bool {
        !matches!((self, owner), (Self::RetainBase, ParameterOwner::Clip))
    }
}

/// Per-parameter ownership and the clip's most recent seven-bit values.
///
/// The instrument supplies dense parameter indices and keeps its editable
/// program in native units. Each slot occupies one byte. A clip repeat keeps
/// its owners. Release the slots on the host's musical clip boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParameterOwnership<const N: usize>([u8; N]);

impl<const N: usize> ParameterOwnership<N> {
    const PROGRAM: u8 = 128;
    const MANUAL: u8 = 129;

    /// Start with every parameter controlled by the editable program.
    #[must_use]
    pub const fn new() -> Self {
        Self([Self::PROGRAM; N])
    }

    /// Current source of the addressed value.
    ///
    /// # Panics
    /// Panics if `index >= N`.
    #[must_use]
    pub const fn owner(&self, index: usize) -> ParameterOwner {
        match self.0[index] {
            Self::PROGRAM => ParameterOwner::Program,
            Self::MANUAL => ParameterOwner::Manual,
            _ => ParameterOwner::Clip,
        }
    }

    /// Current clip value if the clip owns the parameter.
    ///
    /// # Panics
    /// Panics if `index >= N`.
    #[must_use]
    pub fn automated(&self, index: usize) -> Option<u8> {
        let value = self.0[index];
        (value < 128).then_some(value)
    }

    /// Accept a clip write unless the performer claimed the parameter.
    /// Returns false for invalid seven-bit values.
    ///
    /// # Panics
    /// Panics if `index >= N`.
    pub fn automate(&mut self, index: usize, value: u8) -> bool {
        if value >= 128 || self.0[index] == Self::MANUAL {
            return false;
        }
        self.0[index] = value;
        true
    }

    /// Record a live edit and report whether it should reach the DSP now.
    /// The caller updates its editable program under either policy.
    ///
    /// # Panics
    /// Panics if `index >= N`.
    pub fn manual(&mut self, index: usize, policy: ManualPolicy) -> bool {
        if policy == ManualPolicy::TakeOver {
            self.0[index] = Self::MANUAL;
        }
        policy.permits_edit(self.owner(index))
    }

    /// Release an owner, returning the retired clip value when the DSP needs
    /// its underlying program setting restored. A manual edit already sounds.
    ///
    /// # Panics
    /// Panics if `index >= N`.
    pub fn release(&mut self, index: usize) -> Option<u8> {
        let automated = self.automated(index);
        self.0[index] = Self::PROGRAM;
        automated
    }
}

impl<const N: usize> Default for ParameterOwnership<N> {
    fn default() -> Self {
        Self::new()
    }
}
