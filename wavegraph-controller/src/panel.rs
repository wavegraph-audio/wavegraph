//! Button bindings and feedback state shared by all two-deck mappings.
//!
//! Use the connected controller's [`crate::Mapping`] to decode a message
//! and sample its lamps from the same [`Buttons`] snapshot. Keep a separate
//! [`ButtonLights`] cache for each connection. Only accepted writes change it.

use crate::{Control, Deck, LedMethod, buttons::Button};
use core::ops::{Index, IndexMut};

/// The hardware pad banks that affect the host's button layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PadMode {
    /// Recall or store hot cues.
    HotCue,
    /// Operate effects.
    Fx,
    /// Any bank other than hot cues or effects.
    Other,
}

/// A physical pad in the top row of FX mode, from left to right.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FxPad {
    /// First pad.
    One,
    /// Second pad.
    Two,
    /// Third pad.
    Three,
    /// Fourth pad.
    Four,
}

impl FxPad {
    /// Physical order on either deck.
    pub const ALL: [Self; 4] = [Self::One, Self::Two, Self::Three, Self::Four];
}

/// Independent effect selection on the bottom row of the FX bank.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FxSelector {
    /// First pad on the bottom row.
    Five,
    /// Second pad on the bottom row.
    Six,
    /// Third pad on the bottom row.
    Seven,
    /// Fourth pad on the bottom row.
    Eight,
}

impl FxSelector {
    pub(crate) const ALL: [Self; 4] = [Self::Five, Self::Six, Self::Seven, Self::Eight];
}

/// An input accepted by the current button layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    /// A player gesture from the ordinary controller mapping.
    Control(Control),
    /// An unshifted SYNC press.
    Sync(Deck),
    /// A press in the FX pad bank. The host owns the parameter mapping.
    FxPad(Deck, FxPad),
}

/// Software-controlled buttons on one deck. The mapping selects which
/// buttons have physical controls and writable lamps.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DeckButtons {
    /// PLAY and Shift+PLAY.
    pub play: Button,
    /// CUE and Shift+CUE.
    pub cue: Button,
    /// SYNC.
    pub sync: Button,
    /// HOT CUE A through H, including the shifted layer.
    pub hot_cues: [Button; HOT_CUES],
    /// Select a knob assignment. `None` unbinds both FX rows.
    pub fx: Option<FxPad>,
}

/// The current bindings. Index by [`Deck`] to configure one strip.
/// Build from the same player state on input and on each feedback tick.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Buttons {
    decks: [DeckButtons; 2],
    fx_selectors: Option<[Option<FxSelector>; 2]>,
    loop_pads: Option<[Option<u8>; 2]>,
}

impl Index<Deck> for Buttons {
    type Output = DeckButtons;

    fn index(&self, deck: Deck) -> &Self::Output {
        &self.decks[deck.index()]
    }
}

impl IndexMut<Deck> for Buttons {
    fn index_mut(&mut self, deck: Deck) -> &mut Self::Output {
        &mut self.decks[deck.index()]
    }
}

// The fixed prefix ends with both SYNC lamps. Optional banks follow.
const TRANSPORT: usize = 2;
const HOT_CUES: usize = 8;
const STRIP: usize = TRANSPORT + HOT_CUES + FxPad::ALL.len();

impl Buttons {
    /// Size of the fixed layout returned by [`Self::messages`], including SYNC.
    pub const LAMPS: usize = 2 * STRIP + 2;

    /// Maximum number of lamp addresses, including FX selectors and loops.
    pub const MAX_LAMPS: usize = crate::mapping::MAX_LAMPS;

    /// Register the bottom-row selectors alongside each bound FX row.
    /// A deck with an unlisted algorithm uses `None` to darken both pads.
    /// Call on each snapshot for the lifetime of the connection.
    pub fn bind_fx_selectors(&mut self, selected: [Option<FxSelector>; 2]) {
        self.fx_selectors = Some(selected);
    }

    pub(crate) fn fx_selectors(&self) -> Option<[Option<FxSelector>; 2]> {
        self.fx_selectors
    }

    /// Register the two loop banks. Pass each deck's active zero-based pad
    /// or `None` to keep the bank dark while accepting new presses.
    /// Call on every snapshot for the lifetime of the connection.
    pub fn bind_loop_pads(&mut self, selected: [Option<u8>; 2]) {
        self.loop_pads = Some(selected);
    }

    pub(crate) fn loop_pads(&self) -> Option<[Option<u8>; 2]> {
        self.loop_pads
    }

    pub(crate) fn accept(&self, input: Input) -> Option<Input> {
        let available = match input {
            Input::Sync(d) => self[d].sync.available(),
            Input::FxPad(d, _) => self[d].fx.is_some(),
            Input::Control(Control::PlayPause(d) | Control::Stutter(d)) => self[d].play.available(),
            Input::Control(Control::Cue(d, true) | Control::Rewind(d)) => self[d].cue.available(),
            Input::Control(Control::HotCue { deck, slot, .. }) => {
                self[deck].hot_cues[usize::from(slot)].available()
            }
            _ => true,
        };
        available.then_some(input)
    }
}

/// Feedback state for one MIDI connection. A bit per lamp records each
/// accepted value. A second bit distinguishes dark from never sent.
#[derive(Debug, Default)]
#[allow(
    missing_copy_implementations,
    reason = "accepted writes belong to one live connection"
)]
pub struct ButtonLights {
    known: u64,
    lit: u64,
}

const _: () = assert!(Buttons::MAX_LAMPS <= u64::BITS as usize);

impl ButtonLights {
    /// Refresh every lamp after connection loss, including dark pads.
    pub fn invalidate(&mut self) {
        self.known = 0;
    }

    pub(crate) fn forget(&mut self, index: usize) {
        self.known &= !(1_u64 << index);
    }

    // A Note Off with release velocity 64 is still a dark lamp.
    fn on([status, _, velocity]: [u8; 3]) -> bool {
        status & 0xf0 == 0x90 && velocity != 0
    }

    pub(crate) fn transition(&self, slot: usize, message: [u8; 3]) -> bool {
        self.known & (1_u64 << slot) != 0 && self.changed(slot, message)
    }

    fn changed(&self, slot: usize, message: [u8; 3]) -> bool {
        let bit = 1_u64 << slot;
        self.known & bit == 0 || (self.lit & bit != 0) != Self::on(message)
    }

    fn remember(&mut self, slot: usize, message: [u8; 3]) {
        let bit = 1_u64 << slot;
        self.known |= bit;
        if Self::on(message) {
            self.lit |= bit;
        } else {
            self.lit &= !bit;
        }
    }

    // BLE-MIDI running status can omit the status byte when adjacent
    // writes use the same channel. Keep the cache in mapping order and
    // choose only the transmission order here, one accepted write at a time.
    fn next_lamp(
        &self,
        messages: &[[u8; 3]],
        method: LedMethod,
        previous: u8,
        paired_note: Option<u8>,
    ) -> Option<usize> {
        // Prefer a real change on another channel. Darken the old selection
        // before lighting its replacement, even when stepping backwards.
        // Pair equal notes across the decks for the initial repaint.
        let (slot, &[status, note, _]) = messages
            .iter()
            .enumerate()
            .filter(|&(i, m)| self.changed(i, *m))
            .min_by_key(|&(i, m)| {
                if method == LedMethod::OnFirst {
                    return (false, !Self::on(*m), false);
                }
                let off = self.known & (1_u64 << i) != 0 && !Self::on(*m);
                (m[0] == previous, !off, Some(m[1]) != paired_note)
            })?;
        if method == LedMethod::OnFirst || status != previous {
            return Some(slot);
        }

        // Only one channel has work left. Repeat the opposite deck's
        // current value for this note if possible. A single-channel
        // mapping cannot alternate, so still let its change through.
        let other = messages
            .iter()
            .enumerate()
            .filter(|(_, m)| m[0] != previous)
            .min_by_key(|(_, m)| m[1] != note);
        Some(other.map_or(slot, |(i, _)| i))
    }

    pub(crate) fn apply_ordered(
        &mut self,
        messages: &[[u8; 3]],
        method: LedMethod,
        mut previous: u8,
        budget: u32,
        mut send: impl FnMut([u8; 3]) -> bool,
    ) -> u32 {
        let mut paired_note = None;
        for count in 0..budget {
            let Some(slot) = self.next_lamp(messages, method, previous, paired_note) else {
                return count;
            };
            let message = messages[slot];
            if !send(message) {
                return count;
            }
            self.remember(slot, message);
            previous = message[0];
            paired_note = Some(message[1]);
        }
        budget
    }

    pub(crate) fn apply_messages(
        &mut self,
        messages: &[[u8; 3]],
        budget: u32,
        mut send: impl FnMut([u8; 3]) -> bool,
    ) -> u32 {
        let mut count = 0_u32;
        for (i, &message) in messages.iter().enumerate() {
            if count == budget {
                break;
            }
            if !self.changed(i, message) {
                continue;
            }
            if !send(message) {
                break;
            }
            self.remember(i, message);
            count = count.saturating_add(1);
        }
        count
    }
}
