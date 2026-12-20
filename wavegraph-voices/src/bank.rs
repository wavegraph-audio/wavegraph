//! Voice assignment for instruments with a fixed polyphony.

/// A voice's current eligibility for retriggering or stealing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VoiceState {
    /// Available for any key.
    Idle,
    /// Playing this key with the gate open.
    Held(u8),
    /// Assigned to this key after gate-off and eligible for stealing.
    Released(u8),
}

impl VoiceState {
    /// Classify a pitched voice by its amplitude envelope.
    #[must_use]
    pub fn from_envelope(note: u8, envelope: &wavegraph_envelopes::adsr::Envelope) -> Self {
        if envelope.is_idle() {
            Self::Idle
        } else if envelope.is_gated() {
            Self::Held(note)
        } else {
            Self::Released(note)
        }
    }
}

/// Fixed voice slots in descending priority, with the latest assignment first.
/// A slot can hold a voice directly or identify a voice stored elsewhere.
#[derive(Clone, Debug)]
pub struct VoiceBank<V, const N: usize> {
    slots: [V; N],
}

impl<V, const N: usize> VoiceBank<V, N> {
    /// Create a bank from slots in their initial priority order.
    #[must_use]
    pub const fn new(slots: [V; N]) -> Self {
        Self { slots }
    }

    /// All slots in priority order, most recent first.
    #[must_use]
    pub fn slots(&self) -> &[V; N] {
        &self.slots
    }

    /// Access all slots in priority order, most recent first.
    pub fn slots_mut(&mut self) -> &mut [V; N] {
        &mut self.slots
    }

    /// Slots through the last sounding voice. Later slots stay silent until
    /// the next event. Earlier slots can be idle or finish their release mid-span.
    pub fn sounding_prefix_mut(&mut self, sounding: impl Fn(&V) -> bool) -> &mut [V] {
        match self.slots.iter().rposition(sounding) {
            Some(last) => &mut self.slots[..=last],
            None => &mut [],
        }
    }

    /// Select the newest voice assigned to this pitch, including a release tail.
    /// Otherwise take the first idle slot, then the oldest release, then the
    /// oldest held voice. Move the chosen slot to the front so the caller can
    /// strike it and update its state. An empty bank returns `None`.
    pub fn assign(&mut self, note: u8, state: impl Fn(&V) -> VoiceState) -> Option<&mut V> {
        let mut first_idle = None;
        let mut oldest_release = None;
        for (i, slot) in self.slots.iter().enumerate() {
            match state(slot) {
                VoiceState::Held(n) | VoiceState::Released(n) if n == note => {
                    return Some(self.promote(i));
                }
                VoiceState::Idle if first_idle.is_none() => first_idle = Some(i),
                VoiceState::Released(_) => oldest_release = Some(i),
                _ => {}
            }
        }
        let i = first_idle.or(oldest_release).or_else(|| N.checked_sub(1))?;
        Some(self.promote(i))
    }

    /// Move the newest matching slot to the front, preserving the order
    /// of the others. Use this on key-up to steal tails in release order.
    pub fn promote_matching(&mut self, matches: impl Fn(&V) -> bool) -> Option<&mut V> {
        let i = self.slots.iter().position(matches)?;
        Some(self.promote(i))
    }

    fn promote(&mut self, i: usize) -> &mut V {
        self.slots[..=i].rotate_right(1);
        &mut self.slots[0]
    }
}

#[cfg(test)]
mod tests {
    use super::{VoiceBank, VoiceState::*};

    #[test]
    fn a_release_tail_can_outlive_newer_voices() {
        let mut bank = VoiceBank::new([Held(67), Idle, Released(60), Idle]);
        let sounding = |state: &_| *state != Idle;
        assert_eq!(
            bank.sounding_prefix_mut(sounding),
            [Held(67), Idle, Released(60)]
        );
        bank.slots_mut().fill(Idle);
        assert!(bank.sounding_prefix_mut(sounding).is_empty());
    }

    #[test]
    fn a_restrike_takes_precedence_over_idle_slots_and_other_tails() {
        // A mode change can leave multiple voices assigned to the same pitch.
        let mut bank = VoiceBank::new([
            (0, Idle),
            (1, Released(60)),
            (2, Held(60)),
            (3, Released(64)),
        ]);
        let strike = |bank: &mut VoiceBank<_, 4>, note| {
            let slot = bank.assign(note, |&(_, state)| state).expect("four slots");
            slot.1 = Held(note);
            slot.0
        };
        assert_eq!(strike(&mut bank, 60), 1); // newest matching pitch
        assert_eq!(strike(&mut bank, 67), 0); // idle before release
        assert_eq!(strike(&mut bank, 69), 3); // release before held
        assert_eq!(strike(&mut bank, 71), 2); // oldest held
    }
}
