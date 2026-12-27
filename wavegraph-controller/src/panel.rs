//! Bind controller inputs and derive feedback from the same snapshot.

use crate::{Control, Deck, Mapping, buttons::Button};
use core::ops::{Index, IndexMut};

/// The hardware pad banks that affect the host's button layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PadMode {
    /// Recall or store hot cues.
    HotCue,
    /// Operate effects.
    Fx,
    /// A bank without a software binding.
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

/// Software-controlled buttons on one deck. The hardware owns the FX
/// mode selector lamp, so it has no writable entry here.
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
    /// Select one pad and enable all four choices. `None` unbinds the row.
    pub fx: Option<FxPad>,
}

/// The current bindings. Index by [`Deck`] to configure one strip.
/// Build from the same player state on input and on each feedback tick.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Buttons([DeckButtons; 2]);

impl Index<Deck> for Buttons {
    type Output = DeckButtons;

    fn index(&self, deck: Deck) -> &Self::Output {
        &self.0[deck.index()]
    }
}

impl IndexMut<Deck> for Buttons {
    fn index_mut(&mut self, deck: Deck) -> &mut Self::Output {
        &mut self.0[deck.index()]
    }
}

// Each strip starts with PLAY and CUE. SYNC lamps follow both strips.
const TRANSPORT: usize = 2;
const HOT_CUES: usize = 8;
const STRIP: usize = TRANSPORT + HOT_CUES + FxPad::ALL.len();

impl Buttons {
    /// Maximum number of addressable lamps across both strips, including SYNC.
    pub const LAMPS: usize = 2 * STRIP + 2;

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
    known: u32,
    lit: u32,
    last_tx: u32,
    status: u8,
    visited: u32,
}

const _: () = assert!(Buttons::LAMPS <= u32::BITS as usize);

impl ButtonLights {
    /// Refresh every lamp after connection loss, including dark pads.
    pub fn invalidate(&mut self) {
        *self = Self::default();
    }

    /// Send up to `budget` changes and return the accepted count. Pass the
    /// current 100 Hz tick, and return false from `send` if the link is busy.
    /// On a quiet link, mappings with `repair_leds` revisit one current lamp
    /// after 40 ms. Invalidate this cache before switching controllers.
    pub fn update(
        &mut self,
        mapping: &Mapping,
        buttons: &Buttons,
        ticks: u32,
        budget: u32,
        mut send: impl FnMut([u8; 3]) -> bool,
    ) -> u32 {
        if budget == 0 {
            return 0;
        }
        let feedback = mapping.feedback(buttons, ticks);
        // A rejected change owns this poll too. Never retry a full queue
        // with a lower-priority repair. Keep the last accepted status.
        let mut attempted = false;
        let mut status = self.status;
        let count = feedback.apply(self, budget, |message| {
            attempted = true;
            if !send(message) {
                return false;
            }
            status = message[0];
            true
        });
        if count != 0 {
            self.status = status;
            self.last_tx = ticks;
        }
        if attempted {
            return count;
        }
        u32::from(self.repair(mapping.repair_leds(), feedback.messages(), ticks, &mut send))
    }

    // Alternating statuses makes a BLE encoder include the status byte
    // even when two MIDI messages end up in one packet.
    fn next(&self, messages: &[[u8; 3]]) -> Option<(u32, [u8; 3])> {
        // Prefer an unvisited lamp. If every remaining lamp has the
        // preceding status, repeat one current value on another channel.
        // That makes the blocked channel eligible on the next quiet turn.
        // A single-channel map must reuse the preceding status instead.
        let mut repeat = None;
        let mut same = None;
        for (slot, &message) in messages.iter().enumerate() {
            let bit = 1_u32 << slot;
            if message[0] == self.status {
                if self.visited & bit == 0 && same.is_none() {
                    same = Some((bit, message));
                }
            } else if self.visited & bit == 0 {
                return Some((bit, message));
            } else {
                repeat = Some((bit, message));
            }
        }
        repeat.or(same)
    }

    fn repair(
        &mut self,
        enabled: bool,
        messages: &[[u8; 3]],
        now: u32,
        send: &mut impl FnMut([u8; 3]) -> bool,
    ) -> bool {
        // Four quiet ticks at 100 Hz cap background traffic at 25 writes
        // per second.
        if !enabled || now.wrapping_sub(self.last_tx) < 4 {
            return false;
        }
        let Some((bit, message)) = self.next(messages) else {
            return false;
        };
        if !send(message) {
            return false;
        }
        // Slots stay fixed for the connection. Count only mapped lamps,
        // including those that are dark, and retry using current values.
        self.status = message[0];
        self.last_tx = now;
        self.visited |= bit;
        if self.visited.count_ones() == u32::try_from(messages.len()).expect("bounded lamp count") {
            self.visited = 0;
        }
        true
    }

    pub(crate) fn forget(&mut self, index: usize) {
        self.known &= !(1_u32 << index);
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
            let bit = 1_u32 << i;
            let value = if message[2] == 0 { 0 } else { bit };
            if self.known & bit != 0 && self.lit & bit == value {
                continue;
            }
            if !send(message) {
                break;
            }
            self.known |= bit;
            self.lit = (self.lit & !bit) | value;
            count = count.saturating_add(1);
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buttons::{Animation, Rate};

    #[test]
    fn idle_repair_is_optional_and_cycles_only_mapped_lamps() {
        let mut refresh = ButtonLights::default();
        let lamps = [[0x91, 6, 127], [0x91, 7, 0]];
        let mut sent = [[0; 3]; 3];
        let mut slots = sent.iter_mut();
        let mut send = |event| {
            *slots.next().expect("three repairs") = event;
            true
        };
        assert!(!refresh.repair(false, &lamps, 4, &mut send));
        assert!(!refresh.repair(true, &[], 4, &mut send));
        for now in [4, 8, 12] {
            assert!(refresh.repair(true, &lamps, now, &mut send));
        }
        assert_eq!(&sent[..], &[[0x91, 6, 127], [0x91, 7, 0], [0x91, 6, 127]]);
    }

    #[test]
    fn registration_gates_both_layers_but_a_release_can_finish_an_audition() {
        let mut buttons = Buttons::default();
        let deck = Deck::A;
        let press = [0x91, 6, 127];
        let shift = [0x94, 6, 127];
        assert_eq!(buttons.decode(press), None);
        assert_eq!(buttons.decode(shift), None);
        buttons[deck].cue.register();
        assert_eq!(buttons[deck].cue.animation(), Some(Animation::Steady));
        assert!(buttons.messages(15).contains(&press));
        buttons[deck].cue.register().blink(Rate::Fast);
        assert!(!buttons[deck].cue.lit(15));
        assert_eq!(
            buttons.decode(press),
            Some(Input::Control(Control::Cue(deck, true)))
        );
        assert_eq!(
            buttons.decode(shift),
            Some(Input::Control(Control::Rewind(deck)))
        );
        assert_eq!(buttons.decode([0x92, 6, 127]), None);
        buttons[deck].cue.unregister();
        assert!(!buttons[deck].cue.available());
        assert!(!buttons[deck].cue.lit(0));
        assert_eq!(buttons.decode(press), None);
        for release in [[0x81, 6, 42], [0x94, 6, 0]] {
            assert_eq!(
                buttons.decode(release),
                Some(Input::Control(Control::Cue(deck, false)))
            );
        }
    }

    #[test]
    fn an_unlit_slot_can_accept_a_cue_and_fx_selection_is_exclusive() {
        let mut buttons = Buttons::default();
        let deck = Deck::B;
        assert_eq!(buttons.decode([0x97, 0x22, 127]), None);
        assert_eq!(buttons.decode([0x97, 7, 127]), None);
        buttons[deck].hot_cues[7].indicate(false);
        assert!(buttons.messages(0).contains(&[0x97, 7, 0]));
        for (note, clear) in [(7, false), (15, true)] {
            assert_eq!(
                buttons.decode([0x97, note, 127]),
                Some(Input::Control(Control::HotCue {
                    deck,
                    slot: 7,
                    clear
                }))
            );
        }
        buttons[deck].hot_cues[7].unregister();
        assert_eq!(
            buttons.decode([0x87, 15, 64]),
            Some(Input::Control(Control::HotCueRelease { deck, slot: 7 }))
        );
        for selected in FxPad::ALL {
            buttons[deck].fx = Some(selected);
            let messages = buttons.messages(0);
            for (note, pad) in (0x20..).zip(FxPad::ALL) {
                assert_eq!(
                    buttons.decode([0x97, note, 127]),
                    Some(Input::FxPad(deck, pad))
                );
                assert!(messages.contains(&[0x97, note, if pad == selected { 127 } else { 0 }]));
            }
            assert!(!messages.iter().any(|m| m[1] == 0x11));
        }
    }

    #[test]
    fn reselecting_a_bank_refreshes_only_its_pads_including_dark_slots() {
        let mut buttons = Buttons::default();
        let mut lights = ButtonLights::default();
        for deck in [Deck::A, Deck::B] {
            buttons[deck].hot_cues[7].register();
            buttons[deck].fx = Some(FxPad::Three);
        }
        lights.apply(&buttons, 0, u32::MAX, |_| true);
        for (deck, status) in [(Deck::A, 0x96), (Deck::B, 0x97)] {
            lights.refresh_pads(deck, PadMode::Other);
            assert_eq!(lights.apply(&buttons, 0, u32::MAX, |_| true), 0);
            for (mode, bank, active) in [
                (PadMode::HotCue, 0..=7, 7),
                (PadMode::Fx, 0x20..=0x23, 0x22),
            ] {
                lights.refresh_pads(deck, mode);
                assert_eq!(lights.apply(&buttons, 0, 4, |_| false), 0);
                for note in bank {
                    let expected = [status, note, if note == active { 127 } else { 0 }];
                    assert_eq!(lights.apply(&buttons, 0, 1, |m| m == expected), 1);
                }
                assert_eq!(lights.apply(&buttons, 0, u32::MAX, |_| true), 0);
            }
        }
    }

    #[test]
    fn feedback_coalesces_unsent_changes_and_replays_dark_lamps_on_reconnect() {
        let mut buttons = Buttons::default();
        let mut lights = ButtonLights::default();
        let all = u32::try_from(Buttons::LAMPS).expect("small panel");
        let messages = buttons.messages(0);
        for (i, m) in messages.iter().enumerate() {
            assert!(!messages[..i].contains(m));
            assert_eq!(m[2], 0);
        }
        assert_eq!(lights.apply(&buttons, 0, 0, |_| true), 0);
        assert_eq!(lights.apply(&buttons, 0, 3, |_| true), 3);
        assert_eq!(
            lights.apply(&buttons, 0, all, |_| true),
            all.saturating_sub(3)
        );
        buttons[Deck::A].play.register();
        assert_eq!(lights.apply(&buttons, 0, all, |_| false), 0);
        buttons[Deck::A].play.unregister();
        assert_eq!(lights.apply(&buttons, 0, all, |_| true), 0);
        buttons[Deck::B].sync.indicate(true);
        assert_eq!(lights.apply(&buttons, 0, all, |_| false), 0);
        assert_eq!(lights.apply(&buttons, 0, all, |m| m == [0x92, 5, 127]), 1);
        lights.invalidate();
        assert_eq!(lights.apply(&buttons, 0, all, |_| true), all);
    }
}
