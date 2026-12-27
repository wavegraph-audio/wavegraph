//! Bind Mix Ultra inputs and derive feedback from the same snapshot.

use super::PadMode;
use crate::{Control, Deck, Gesture, LedMethod, buttons::Button, mapping::ULTRA};
use core::ops::{Index, IndexMut};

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

/// An input accepted by a Mix Ultra button layout.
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
    /// Select a knob assignment. `None` unbinds both FX rows.
    pub fx: Option<FxPad>,
}

/// The current bindings. Index by [`Deck`] to configure one strip.
/// Build from the same player state on input and on each feedback tick.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Buttons([DeckButtons; 2], Option<[Option<FxSelector>; 2]>);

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

// The fixed prefix ends with both SYNC lamps. Optional selectors come last.
const TRANSPORT: usize = 2;
const HOT_CUES: usize = 8;
const STRIP: usize = TRANSPORT + HOT_CUES + FxPad::ALL.len();

impl Buttons {
    /// Size of the original Mix Ultra layout, including SYNC.
    pub const LAMPS: usize = 2 * STRIP + 2;

    /// Maximum number of lamp addresses with both selector rows.
    pub const MAX_LAMPS: usize = Self::LAMPS + 2 * FxSelector::ALL.len();

    /// Register the bottom-row selectors alongside each bound FX row.
    /// A deck with an unlisted algorithm uses `None` to darken both pads.
    /// Call on each snapshot for the lifetime of the connection.
    pub fn bind_fx_selectors(&mut self, selected: [Option<FxSelector>; 2]) {
        self.1 = Some(selected);
    }

    pub(crate) fn fx_selectors(&self) -> Option<[Option<FxSelector>; 2]> {
        self.1
    }

    /// Filter presses using the binding that supplies each lamp.
    /// Always forward releases in case a preview outlived its binding.
    /// Knobs, wheels, and hardware mode selectors pass through unchanged.
    #[must_use]
    pub fn decode(&self, message: [u8; 3]) -> Option<Input> {
        match ULTRA.decode(self, message)? {
            Gesture::Input(input) => Some(input),
            _ => None,
        }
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

    /// The original 30 lamps at the given 100 Hz tick. Use
    /// [`crate::Mapping::feedback`] to include optional FX selectors.
    #[must_use]
    pub fn messages(&self, ticks: u32) -> [[u8; 3]; Self::LAMPS] {
        let frame = ULTRA.feedback(self, ticks);
        core::array::from_fn(|i| frame.messages[i])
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

    /// Replay only the selected pad bank on the next feedback ticks.
    /// The controller can ignore writes while that bank is hidden. Call
    /// this even when a press reselects the same bank after reconnecting.
    pub fn refresh_pads(&mut self, deck: Deck, mode: PadMode) {
        ULTRA.refresh_pads(self, deck, mode);
    }

    pub(crate) fn forget(&mut self, index: usize) {
        self.known &= !(1_u64 << index);
    }

    /// Send up to `budget` changed messages and return the accepted count.
    /// Sample at a shared 100 Hz tick. When `send` declines a message,
    /// stop immediately. The next call considers the latest bindings,
    /// so an obsolete edge never queues behind a busy transmitter.
    pub fn apply(
        &mut self,
        buttons: &Buttons,
        ticks: u32,
        budget: u32,
        send: impl FnMut([u8; 3]) -> bool,
    ) -> u32 {
        ULTRA.feedback(buttons, ticks).apply(self, budget, send)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buttons::{Animation, Rate};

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
        assert!(buttons.messages(20).contains(&press));
        buttons[deck].cue.register().blink(Rate::Fast);
        assert!(!buttons[deck].cue.lit(20));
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
    fn effect_selection_is_independent_of_the_knob_and_requires_the_fx_bank() {
        let mut buttons = Buttons::default();
        let deck = Deck::B;
        let status = [0x97, 0x25, 127];
        buttons[deck].fx = Some(FxPad::Two);
        assert_eq!(ULTRA.fx_selector_press(&buttons, status), None);
        assert_eq!(ULTRA.feedback(&buttons, 0).messages().len(), 30);
        buttons.bind_fx_selectors([None, Some(FxSelector::Six)]);
        let notes: [u8; FxSelector::ALL.len()] = [0x24, 0x25, 0x26, 0x27];
        for (note, pad) in notes.into_iter().zip(FxSelector::ALL) {
            assert_eq!(
                ULTRA.fx_selector_press(&buttons, [0x97, note, 127]),
                Some((deck, pad))
            );
            assert_eq!(ULTRA.fx_selector_press(&buttons, [0x97, note, 0]), None);
            assert_eq!(ULTRA.fx_selector_press(&buttons, [0x87, note, 64]), None);
        }
        let full = ULTRA.feedback(&buttons, 0);
        let messages = full.messages();
        assert_eq!(messages.len(), Buttons::MAX_LAMPS);
        assert_eq!(&messages[..Buttons::LAMPS], &buttons.messages(0));
        assert!(messages.contains(&[0x97, 0x21, 127]));
        assert!(messages.contains(&[0x97, 0x24, 0]));
        assert!(messages.contains(&status));
        buttons[deck].fx = None;
        assert_eq!(ULTRA.fx_selector_press(&buttons, status), None);
        let dark = ULTRA.feedback(&buttons, 0);
        assert!(dark.messages().contains(&[0x97, 0x25, 0]));
    }

    #[test]
    fn both_fx_rows_leave_all_eight_hot_cues_available_on_each_deck() {
        let mut buttons = Buttons::default();
        buttons.bind_fx_selectors([Some(FxSelector::Five), Some(FxSelector::Six)]);
        for (deck, ch) in [(Deck::A, 0x96), (Deck::B, 0x97)] {
            buttons[deck].fx = Some(FxPad::Three);
            for slot in 0..8_u8 {
                buttons[deck].hot_cues[usize::from(slot)].register();
                let press = [ch, slot, 127];
                assert_eq!(ULTRA.fx_selector_press(&buttons, press), None);
                assert_eq!(
                    buttons.decode(press),
                    Some(Input::Control(Control::HotCue {
                        deck,
                        slot,
                        clear: false
                    }))
                );
                assert!(ULTRA.feedback(&buttons, 0).messages().contains(&press));
            }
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
