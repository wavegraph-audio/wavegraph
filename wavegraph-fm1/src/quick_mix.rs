//! Momentary GLO mixer over an instrument page.

use crate::{
    mixer::Mixer,
    panel::{CHANNELS, Channel, Navigation, View},
};
use fm1_controls::{Gesture, TapHold};

pub(super) const MUTE_KEYS: [u8; CHANNELS] = [
    crate::keys::STEP_KEYS[0],
    crate::keys::STEP_KEYS[1],
    crate::keys::STEP_KEYS[2],
    crate::keys::STEP_KEYS[3],
];

/// At 100 Hz, an unused GLO press becomes a momentary mixer after 350 ms.
pub(super) const fn button() -> TapHold {
    TapHold::new(35)
}

/// Using a mixer control claims the press immediately, even on the first sweep.
pub(super) fn tap(button: &mut TapHold, pressed: bool, down: bool, used: bool, tick: u32) -> bool {
    let gesture = button.update(Some(()), pressed, down, tick);
    if used {
        button.activate();
    }
    gesture == Some(Gesture::Tap)
}

pub(super) fn available(nav: &Navigation) -> bool {
    nav.instrument_swap.is_none()
        && matches!(
            nav.view,
            View::Scope
                | View::VoiceMode
                | View::SampleEdit
                | View::Envelope
                | View::Arp
                | View::Lfo
                | View::Fx
        )
}

/// Preserve the original page, its cursor, and focus in the panel's navigation state.
pub(super) fn display(mut nav: Navigation, active: bool) -> Navigation {
    if active {
        nav.view = View::Mixer;
        nav.picker_feedback = None;
    }
    nav
}

/// One edge per strip, including simultaneous SEL and the focused strip's mute key.
pub(super) fn mutes(mixer: &mut Mixer, focus: Channel, sel: bool, pressed: [bool; CHANNELS]) {
    for (i, (strip, key)) in mixer.0.iter_mut().zip(pressed).enumerate() {
        strip.enabled ^= key || (sel && i == focus.index());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::PageButton;

    #[test]
    fn tap_fires_once_and_a_hold_restores_the_editor_and_its_cursor() {
        let mut nav = Navigation::INITIAL;
        nav.press(PageButton::Fx);
        nav.press(PageButton::Edit);
        nav.turn(1, 0);
        let editor = nav;
        let mut mix = button();
        assert!(!tap(&mut mix, true, true, false, u32::MAX - 10));
        assert!(!tap(&mut mix, false, true, false, 23));
        assert_eq!(display(nav, mix.is_held()), editor);
        assert!(!tap(&mut mix, false, true, false, 24));
        assert_eq!(display(nav, mix.is_held()).view, View::Mixer);
        assert_eq!(display(nav, mix.is_held()).focus, nav.focus);
        assert!(!tap(&mut mix, false, false, false, 50));
        assert_eq!(display(nav, mix.is_held()), editor);

        assert!(!tap(&mut mix, true, true, false, 51));
        assert!(tap(&mut mix, false, false, false, 52));
        assert!(!tap(&mut mix, false, false, false, 53));
        // No scan between crossing the hold deadline and releasing.
        assert!(!tap(&mut mix, true, true, false, 60));
        assert!(!tap(&mut mix, false, false, false, 95));
    }

    #[test]
    fn immediate_mix_claims_only_new_mute_presses_and_consumes_the_glo_release() {
        let mut mix = button();
        let mut mixer = Mixer::INITIAL;
        // A white-key press or fader detent can arrive in the same sweep as GLO.
        assert!(!tap(&mut mix, true, true, true, 0));
        assert!(mix.is_held());
        assert_eq!(MUTE_KEYS, [0, 2, 4, 6]);
        // First key already held, second just pressed along with SEL on channel 2.
        mutes(&mut mixer, Channel::Two, true, [false, true, false, false]);
        mutes(&mut mixer, Channel::Two, false, [false; CHANNELS]);
        assert_eq!(mixer.0.map(|s| s.enabled), [true, false, true, true]);
        assert!(!tap(&mut mix, false, false, false, 1));
        assert!(!mix.is_held());
    }

    #[test]
    fn another_page_can_cancel_the_pending_tap_or_an_active_layer() {
        for used in [false, true] {
            let mut mix = button();
            assert!(!tap(&mut mix, true, true, used, 0));
            mix.cancel();
            assert!(!tap(&mut mix, false, true, true, 80));
            assert!(!mix.is_held());
            assert!(!tap(&mut mix, false, false, false, 81));
        }
        let mut nav = Navigation::INITIAL;
        assert!(available(&nav));
        nav.press(PageButton::Seq);
        assert!(!available(&nav));
    }
}
