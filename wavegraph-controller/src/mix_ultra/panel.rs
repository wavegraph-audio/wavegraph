//! Compatibility methods for callers using the fixed Mix Ultra mapping.

use super::{ButtonLights, Buttons, Deck, Gesture, Input, PadMode, ULTRA};

impl Buttons {
    /// Decode a Mix Ultra input using the binding that supplies each lamp.
    /// Use [`crate::Mapping::decode`] to handle the connected model's full
    /// set of gestures, including browser presses and bank changes.
    #[must_use]
    pub fn decode(&self, message: [u8; 3]) -> Option<Input> {
        match ULTRA.decode(self, message)? {
            Gesture::Input(input) => Some(input),
            _ => None,
        }
    }

    /// The original 30 Mix Ultra lamps at the given 100 Hz tick. Use
    /// [`crate::Mapping::feedback`] to include optional FX selectors and loops.
    #[must_use]
    pub fn messages(&self, ticks: u32) -> [[u8; 3]; Self::LAMPS] {
        let frame = ULTRA.feedback(self, ticks);
        core::array::from_fn(|i| frame.messages[i])
    }
}

impl ButtonLights {
    /// Replay the selected Mix Ultra bank on the next feedback ticks.
    /// For other models, use [`crate::Mapping::refresh_pads`].
    /// The controller can ignore writes while that bank is hidden. Call
    /// this even when a press reselects the same bank after reconnecting.
    pub fn refresh_pads(&mut self, deck: Deck, mode: PadMode) {
        ULTRA.refresh_pads(self, deck, mode);
    }

    /// Send up to `budget` changed Mix Ultra messages and return the accepted count.
    /// For other models, use [`crate::Mapping::feedback`] and [`crate::Feedback::apply`].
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buttons::{Animation, Rate};
    use crate::{
        Control,
        panel::{FxPad, FxSelector},
    };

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
        assert_eq!(messages.len(), Buttons::LAMPS + 2 * FxSelector::ALL.len());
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
