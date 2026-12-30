//! Each hardware pad bank addresses the Beat FX unit on its own strip.
//! Panel visibility is independent of both the routing and the audio latch.

use super::{Bank, Beat, Channel, Controls, FxKnob, Route};
use wavegraph_controller::panel::{FxPad, FxSelector};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FxModes {
    /// A target also records that the strip is in its FX pad bank.
    knobs: [Option<FxKnob>; 2],
    /// The last selector to leave may close only a pane we opened.
    pub(super) implicit: bool,
}

impl FxModes {
    pub(super) const fn new() -> Self {
        Self {
            knobs: [None; 2],
            implicit: false,
        }
    }
}

impl Controls {
    /// A strip outside the FX bank always controls its filter.
    pub(crate) fn fx_knobs(&self) -> [Option<FxKnob>; 2] {
        self.modes.knobs
    }

    pub(crate) fn enter_fx(&mut self, i: usize) {
        self.editor = Route::DECKS[i];
        self.fx.enable(self.editor, true);
        if self.modes.knobs[i].is_none() {
            self.decks[i].select_insert(Channel::Filter);
            self.modes.knobs[i] = Some(FxKnob::Insert);
        }
        self.show_fx();
    }

    fn show_fx(&mut self) {
        if self.browser.open {
            self.browser.home();
        }
        if self.bank != Bank::Fx {
            self.bank = Bank::Fx;
            self.eq_row = false;
            self.modes.implicit = true;
        }
    }

    fn address_fx(&mut self, i: usize) {
        self.editor = Route::DECKS[i];
        // A reconnection may have missed the selector itself.
        if self.modes.knobs[i].is_none() {
            self.enter_fx(i);
        } else {
            // Reopen a dismissed pane without undoing a panel bypass
            // or interrupting an active master effect.
            self.show_fx();
        }
    }

    pub(crate) fn select_beat(&mut self, i: usize, pad: FxSelector) {
        self.address_fx(i);
        self.fx.unit_mut(self.editor).set_beat(match pad {
            FxSelector::Five => Beat::Echo,
            FxSelector::Six => Beat::Flanger,
            FxSelector::Seven => Beat::Spiral,
            FxSelector::Eight => Beat::Slicer,
        });
    }

    pub(crate) fn fx_pad(&mut self, i: usize, pad: FxPad) {
        self.address_fx(i);
        self.modes.knobs[i] = Some(match pad {
            FxPad::One | FxPad::Two => {
                self.decks[i].select_insert(if pad == FxPad::One {
                    Channel::Filter
                } else {
                    Channel::Reverb
                });
                FxKnob::Insert
            }
            FxPad::Three | FxPad::Four => {
                if pad == FxPad::Three {
                    FxKnob::Depth
                } else {
                    FxKnob::Interval
                }
            }
        });
    }

    pub(crate) fn leave_fx(&mut self, i: usize) {
        if self.modes.knobs[i].take().is_none() {
            return;
        }
        let route = Route::DECKS[i];
        self.fx.enable(route, false);
        self.decks[i].select_insert(Channel::Filter);
        if self.modes.knobs == [None; 2] {
            if self.modes.implicit {
                self.dismiss_fx();
            }
        } else if self.editor == route {
            self.editor = if i == 0 { Route::B } else { Route::A };
        }
    }

    pub(crate) fn dismiss_fx(&mut self) {
        if self.bank == Bank::Fx {
            self.bank = Bank::Mix;
        }
        self.modes.implicit = false;
    }

    /// Give control back to the panel without disturbing the live mix.
    #[cfg(any(target_os = "none", test))]
    pub(crate) fn detach_fx(&mut self) {
        self.modes = FxModes::new();
    }
}
