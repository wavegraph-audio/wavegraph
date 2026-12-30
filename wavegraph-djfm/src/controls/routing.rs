//! Resolve performance controls after navigation, once per panel sweep.
//! Keep the router in the scanner. The LCD and audio worker only need
//! the results of gestures, never a copy of an outstanding press.

use super::{Bank, Controls, Encoder, MAX_DRIVE_DB, PianoKey, turn_bounded};
#[cfg(feature = "browser")]
use fm1_controls::Button;
use fm1_controls::layers::{Layout, Router};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Layer {
    Decks,
    Fx,
    Eq,
    Limiter,
    #[cfg(feature = "browser")]
    Picker,
    #[cfg(feature = "browser")]
    Modal,
}

pub(crate) type PanelRouter = Router<Layer>;

impl Controls {
    /// A library opened from the controller can temporarily cover FX.
    /// Both piano feedback and key capture follow the visible editor.
    pub(super) fn fx_visible(&self) -> bool {
        #[cfg(feature = "browser")]
        if self.browser.open {
            return false;
        }
        self.bank == Bank::Fx
    }

    /// Leave unclaimed inputs with the decks. FX owns both colors even
    /// when the selected effect has no editable steps. Changing rows
    /// moves the knobs without interrupting the piano roll.
    pub(super) fn layout(&self) -> Layout<Layer> {
        use Encoder::{Knob1, Knob2, Knob3, Knob4};
        let mut layout = Layout::new(Layer::Decks);
        match self.bank {
            Bank::Mix => {}
            Bank::Fx => {
                layout.capture_all(Layer::Fx, Encoder::KNOBS);
                if self.fx_visible() {
                    layout.capture_all(Layer::Fx, PianoKey::all());
                }
                if self.eq_row {
                    layout.capture_all(Layer::Eq, [Knob1, Knob2, Knob3]);
                    layout.block(Knob4);
                }
            }
            Bank::Master => {
                layout.capture(Layer::Limiter, Knob1);
                for knob in [Knob2, Knob3, Knob4] {
                    layout.block(knob);
                }
            }
        }

        #[cfg(feature = "browser")]
        if self.browser.open {
            use Button::{OctaveDown, OctaveUp};
            let [back, next] = self.browser.pages();
            for (key, available) in [(OctaveDown, back), (OctaveUp, next)] {
                if available {
                    layout.capture(Layer::Picker, key);
                } else {
                    layout.block(key);
                }
            }
            // The controller can open the list over an editor. Keep
            // the live mix and FX knobs, but protect hidden EQ and drive.
            if self.bank == Bank::Master || (self.bank == Bank::Fx && self.eq_row) {
                for knob in Encoder::KNOBS {
                    layout.block(knob);
                }
            }
        }
        layout
    }

    // The preview supplies detents separately from the switch scan. Use
    // the same ownership lookup for its turns and the hardware encoders.
    pub(super) fn knobs(
        &mut self,
        layout: &Layout<Layer>,
        turn: impl Fn(Encoder) -> i8,
        was_synced: bool,
    ) {
        let deltas = |owner| {
            Encoder::KNOBS.map(|k| {
                if layout.owner(k) == Some(owner) {
                    turn(k)
                } else {
                    0
                }
            })
        };
        let [k1, k2, k3, k4] = deltas(Layer::Decks);
        if [k1, k2, k3, k4] != [0; 4] {
            // A turn from the unlink sweep must not replace the restored
            // tempo. Both channel gains stay live.
            let frozen = was_synced || self.sync_active();
            #[cfg(feature = "browser")]
            {
                self.load_indicator[0] &= k1 == 0 && k2 == 0;
                self.load_indicator[1] &= k3 == 0 && k4 == 0;
            }
            self.decks[0].mix(if frozen { 0 } else { k1 }, k2);
            self.decks[1].mix(if frozen { 0 } else { k4 }, k3);
        }

        let [k1, k2, k3, k4] = deltas(Layer::Fx);
        if [k1, k2, k3, k4] != [0; 4] {
            let i = self.insert_deck();
            #[cfg(feature = "browser")]
            {
                self.load_indicator[i] &= k1 == 0 && k2 == 0;
                if k3 != 0 || k4 != 0 {
                    self.dismiss_fx_indicator();
                }
            }
            self.decks[i].inserts(k1, k2);
            let unit = self.fx.unit_mut(self.editor);
            unit.depth = turn_bounded(unit.depth, k3, 5, 0..=100);
            unit.division = turn_bounded(unit.division, k4, 1, 0..=unit.max_division());
        }

        let [k1, k2, k3, _] = deltas(Layer::Eq);
        if [k1, k2, k3] != [0; 3] {
            let deck = &mut self.decks[self.focus];
            for (index, delta) in [k1, k2, k3].into_iter().enumerate() {
                deck.eq[index] = deck.eq[index].saturating_add(delta).clamp(-12, 12);
            }
            #[cfg(feature = "browser")]
            {
                self.load_indicator[self.focus] = false;
            }
        }

        let [drive, ..] = deltas(Layer::Limiter);
        if drive != 0 {
            self.drive_db = turn_bounded(self.drive_db, drive, 1, 0..=MAX_DRIVE_DB);
            if self.drive_db == 0 {
                self.bypassed = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::{Beat, Route};
    use fm1_controls::{Button, Scan, Switch};

    #[test]
    fn a_scrub_survives_glo_but_cannot_cross_fx_in_either_direction() {
        let mut c = Controls::new();
        let mut router = PanelRouter::new();
        let key = Switch::Piano(PianoKey::WHITE[0]);
        let held = [key];
        let glo = [key, Button::Glo.into()];
        let fx = [key, Button::Fx.into()];
        c.fx.unit_mut(Route::A).set_beat(Beat::Slicer);
        let pattern = c.edited_fx().pattern;

        c.scan(&mut router, &Scan::from_switches(&[], &held));
        assert_eq!(c.decks[0].scrub, -1);
        c.route(&mut router, &Scan::from_switches(&held, &glo), |k| {
            if k == Encoder::Knob1 { 3 } else { 0 }
        });
        assert_eq!(c.programmed_drive(), 3);
        assert_eq!((c.decks[0].pitch, c.decks[0].scrub), (0, -1));

        c.scan(&mut router, &Scan::from_switches(&glo, &fx));
        assert_eq!(c.decks[0].scrub, 0);
        assert_eq!(c.edited_fx().pattern, pattern);
        c.scan(&mut router, &Scan::from_switches(&fx, &held));
        c.scan(&mut router, &Scan::from_switches(&held, &fx));
        assert_eq!(c.bank, Bank::Mix);
        assert_eq!(c.decks[0].scrub, 0);
        c.scan(&mut router, &Scan::from_switches(&fx, &[]));
        c.scan(&mut router, &Scan::from_switches(&[], &held));
        assert_eq!(c.decks[0].scrub, -1);
    }

    #[test]
    fn the_eq_row_passes_steps_and_transport_but_reserves_k4() {
        let mut c = Controls::new();
        let mut router = PanelRouter::new();
        c.fx.unit_mut(Route::A).set_beat(Beat::Slicer);
        let before = c.edited_fx();
        let keys = [
            Button::Fx.into(),
            Button::Play.into(),
            PianoKey::WHITE[0].into(),
        ];
        c.route(&mut router, &Scan::from_switches(&[], &keys), |k| match k {
            Encoder::Select | Encoder::Knob1 | Encoder::Knob4 => 1,
            _ => 0,
        });
        assert!(c.eq_row);
        assert!(c.decks[0].playing);
        assert_eq!(c.decks[0].eq, [1, 0, 0]);
        assert_eq!(c.decks[0].amount, 0);
        assert_eq!(c.decks[0].scrub, 0);
        assert_eq!(c.edited_fx().pattern.bits(), before.pattern.bits() ^ 1);
        assert_eq!(c.edited_fx().division, before.division);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn saving_retires_platter_holds_even_when_mix_returns_before_key_up() {
        use crate::hot_cues::Save;
        let mut c = Controls::new();
        let mut router = PanelRouter::new();
        let keys = [Switch::Piano(PianoKey::BLACK[0])];
        c.scan(&mut router, &Scan::from_switches(&[], &keys));
        assert_eq!(c.decks[0].nudge, -1);
        for state in [Save::Requested, Save::Clean] {
            c.cue_save = state;
            c.scan(&mut router, &Scan::from_switches(&keys, &keys));
            assert_eq!(c.decks[0].nudge, 0);
        }
    }

    #[cfg(feature = "browser")]
    #[test]
    fn an_unlit_octave_partner_still_cancels_a_page_tap() {
        let mut c = Controls::new();
        let mut router = PanelRouter::new();
        c.browser.select();
        let shown = c.browser;
        c.browser.show_pages(&shown, [false, true]);
        let both = [Button::OctaveUp.into(), Button::OctaveDown.into()];
        let up = &both[..1];
        for (old, new) in [
            (&[][..], up),
            (up, &both[..]),
            (&both[..], up),
            (up, &[][..]),
        ] {
            c.scan(&mut router, &Scan::from_switches(old, new));
        }
        assert_eq!(c.browser.pop(), None);
        c.scan(&mut router, &Scan::from_switches(&[], up));
        c.scan(&mut router, &Scan::from_switches(up, &[]));
        assert_eq!(c.browser.pop(), Some(crate::browser::Command::Page(6)));
    }
}
