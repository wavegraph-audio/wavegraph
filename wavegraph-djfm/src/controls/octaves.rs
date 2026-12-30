//! OCT- and OCT+ share a recovery chord. Wait for release so a
//! staggered chord never plays a stray semitone. A held recovery
//! chord consumes the pending edit.

use super::{Bank, Controls};
use fm1_controls::{Button, Scan};
use wavegraph_controller::Deck;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tap {
    Down,
    Up,
    Reset,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Press {
    pub(super) deck: Deck,
    tap: Tap,
}

impl Press {
    // A switch held across a focus change or load cannot start a new
    // gesture. Require a fresh edge on each switch in the pair.
    fn start(scan: &Scan, deck: Deck) -> Option<Self> {
        use Button::{OctaveDown as Down, OctaveUp as Up};
        let tap = match (scan.is_down(Down), scan.is_down(Up)) {
            (true, true) if scan.pressed(Down) && scan.pressed(Up) => Tap::Reset,
            (true, false) if scan.pressed(Down) => Tap::Down,
            (false, true) if scan.pressed(Up) => Tap::Up,
            _ => return None,
        };
        Some(Self { deck, tap })
    }
}

impl Controls {
    /// Bind both the tap and its direction lamps to transport focus.
    /// The FX editor can point at the other deck or the master bus.
    pub(super) fn octave_offset(&self, platters: bool) -> Option<i8> {
        let deck = &self.decks[self.focus];
        (platters
            && !self.browser.open
            && matches!(self.bank, Bank::Mix | Bank::Fx)
            && self.can_edit_key(self.focus))
        .then_some(if deck.key_lock { deck.semitones } else { 0 })
    }

    /// Return true if a release took the key controls for this sweep.
    pub(super) fn update_octaves(
        &mut self,
        scan: &Scan,
        pending: Option<Press>,
        platters: bool,
    ) -> bool {
        use Button::{OctaveDown as Down, OctaveUp as Up};

        let Some(shift) = self.octave_offset(platters) else {
            return false;
        };
        let deck = [Deck::A, Deck::B][self.focus];
        // A release can coincide with a fresh press of the other button.
        // Only overlapping levels form a chord.
        self.octave = Press::start(scan, deck);
        let Some(mut press) = pending.filter(|p| p.deck == deck) else {
            return false;
        };
        let down = scan.is_down(Down);
        let up = scan.is_down(Up);
        if down && up {
            press.tap = Tap::Reset;
        }
        let held = match press.tap {
            Tap::Down => down,
            Tap::Up => up,
            Tap::Reset => down || up,
        };
        if held {
            self.octave = Some(press);
            return false;
        }

        // As in djay, a semitone step engages lock relative to the
        // recording. Clearing the offset alone leaves EDIT as it was.
        if press.tap != Tap::Reset {
            self.decks[self.focus].key_lock = true;
        }
        self.manual_key(match press.tap {
            Tap::Down => shift.saturating_sub(1),
            Tap::Up => shift.saturating_add(1),
            Tap::Reset => 0,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        controls::{Beat, Id, PanelLights, Route},
        stream::State,
    };
    use Button::{OctaveDown as Down, OctaveUp as Up};
    use fm1_controls::Encoder;
    use wavegraph_media::key::Key;

    fn decks() -> Controls {
        let mut c = Controls::new();
        for i in 0..2 {
            assert!(c.load_usb(i));
            c.decks[i].usb_audio = State::Ready;
            c.set_bpm(i, [12_000, 12_500][i]);
        }
        c.focus = 0;
        c
    }

    fn tap(c: &mut Controls, button: Button) {
        let keys = [button.into()];
        c.scan(&Scan::from_switches(&[], &keys));
        c.scan(&Scan::from_switches(&keys, &[]));
    }

    fn duty(c: &Controls) -> [u8; 2] {
        let mut lights = PanelLights::default();
        let mut lit = [0_u8; 2];
        for _ in 0..6 {
            let leds = c.leds(&mut lights, 0);
            for (i, button) in [Down, Up].into_iter().enumerate() {
                lit[i] = lit[i].saturating_add(u8::from(leds.is_on(button)));
            }
        }
        lit
    }

    #[test]
    fn stepping_a_match_keeps_the_tempo_link_and_only_changes_the_focused_key() {
        let mut c = decks();
        c.keys = [Key::from_label("8B"), Key::from_label("10A")];
        tap(&mut c, Button::Seq);
        tap(&mut c, Button::Lfo);
        assert!(c.sync_active() && c.buttons()[Id::Lfo].is_on());
        assert_eq!(c.decks[0].semitones, 2);
        let mut expected = c.decks;
        expected[0].semitones = 1;
        tap(&mut c, Down);
        assert!(!c.buttons()[Id::Lfo].is_on());
        assert_eq!(c.decks, expected);
        assert_eq!(duty(&c), [1, 6]);

        // Bypass remembers +1 for EDIT. A new OCT tap instead starts
        // at the recorded key, even with the tempo fader off center.
        tap(&mut c, Button::Edit);
        assert!(!c.decks[0].key_lock);
        assert_ne!(c.decks[0].pitch, 0);
        assert_eq!(duty(&c), [1, 1]);
        tap(&mut c, Down);
        expected[0].semitones = -1;
        assert_eq!(c.decks, expected);
        assert_eq!(duty(&c), [6, 1]);
    }

    #[test]
    fn untagged_track_steps_in_fx_on_the_routing_sweep() {
        let mut c = decks();
        tap(&mut c, Button::Fx);
        assert_eq!(c.editor, Route::A);
        c.apply(|b| b == Up, |_| false, |e| i8::from(e == Encoder::Presets));
        c.apply(|_| false, |_| false, |e| i8::from(e == Encoder::Algorithm));
        assert_eq!(c.edited_fx().beat, Beat::Spiral);
        assert_eq!(c.decks.map(|d| d.semitones), [0, 1]);
        assert_eq!(c.editor, Route::B);
        assert_eq!(c.load_indicator, [true, false]);
        assert_eq!(duty(&c), [1, 6]);
        for _ in 0..3 {
            tap(&mut c, Up);
        }
        assert_eq!(c.decks[1].semitones, 2);
        for _ in 0..5 {
            tap(&mut c, Down);
        }
        assert_eq!(c.decks[1].semitones, -2);
        assert_eq!(duty(&c), [6, 1]);
        c.apply(|_| false, |_| false, |e| -i8::from(e == Encoder::Presets));
        assert_eq!(duty(&c), [1, 1]);
    }

    #[test]
    fn overlapping_presses_reset_on_final_release_without_a_stray_step() {
        let mut c = decks();
        let both = [Down.into(), Up.into()];
        let down = &both[..1];
        let up = &both[1..];
        for first in [down, up, &both] {
            tap(&mut c, Up);
            c.scan(&Scan::from_switches(&[], first));
            c.scan(&Scan::from_switches(first, &both));
            c.scan(&Scan::from_switches(&both, down));
            assert_eq!(c.decks[0].semitones, 1);
            c.scan(&Scan::from_switches(down, &[]));
            assert_eq!(c.decks[0].semitones, 0);
            assert!(c.decks[0].key_lock);
        }
        c.scan(&Scan::from_switches(&[], down));
        c.scan(&Scan::from_switches(down, down));
        assert_eq!(c.decks[0].semitones, 0);
        c.scan(&Scan::from_switches(down, up));
        assert_eq!(c.decks[0].semitones, -1);
        c.scan(&Scan::from_switches(up, &[]));
        assert_eq!(c.decks[0].semitones, 0);
    }

    #[test]
    fn short_chord_clears_a_match_or_a_bypassed_shift_and_leaves_lock_alone() {
        let mut c = decks();
        c.keys = [Key::from_label("8B"), Key::from_label("10A")];
        let both = [Down.into(), Up.into()];
        for locked in [true, false] {
            tap(&mut c, Button::Lfo);
            assert!(c.key_synced[0]);
            if !locked {
                tap(&mut c, Button::Edit);
            }
            c.scan(&Scan::from_switches(&[], &both));
            assert_eq!(c.decks[0].semitones, 2);
            c.scan(&Scan::from_switches(&both, &[]));
            assert!(!c.key_synced[0]);
            assert_eq!(c.decks[0].semitones, 0);
            assert_eq!(c.decks[0].key_lock, locked);
            assert_eq!(duty(&c), [1, 1]);
        }
    }

    #[test]
    fn focus_load_modal_and_fault_cancel_pending_taps() {
        let mut c = decks();
        let key = [Up.into()];
        let press = Scan::from_switches(&[], &key);
        let release = Scan::from_switches(&key, &[]);
        c.scan(&press);
        c.apply(
            |_| false,
            |s| s == key[0],
            |e| i8::from(e == Encoder::Presets),
        );
        c.scan(&release);
        assert_eq!(c.focus, 1);
        assert_eq!(c.decks.map(|d| d.semitones), [0, 0]);
        c.scan(&press);
        assert!(c.load_usb(1));
        c.decks[1].usb_audio = State::Ready;
        c.scan(&release);
        assert_eq!(c.decks[1].semitones, 0);
        c.scan(&press);
        tap(&mut c, Button::Sel);
        assert!(c.browser.open);
        tap(&mut c, Up);
        tap(&mut c, Button::Home);
        assert_eq!(c.decks[1].semitones, 0);
        c.scan(&press);
        c.key_fault = true;
        c.scan(&release);
        tap(&mut c, Up);
        assert_eq!(c.decks[1].semitones, 0);
    }
}
