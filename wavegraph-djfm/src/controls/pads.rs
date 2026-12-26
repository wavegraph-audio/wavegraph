//! Two independent hardware pad banks share one routed Beat FX unit.
//! Panel visibility is independent of both the routing and the audio latch.

use super::{Bank, Channel, Controls, FxKnob, Route};
use wavegraph_controller::mix_ultra::FxPad;

const ROUTES: [Route; 2] = [Route::A, Route::B];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FxModes {
    active: [bool; 2],
    /// Only the routed deck can acquire a shared parameter. Its own
    /// insert selection survives a transfer to the opposite deck.
    pub(super) shared: FxKnob,
    /// The last selector to leave may close only a pane we opened.
    pub(super) implicit: bool,
}

impl FxModes {
    pub(super) const fn new() -> Self {
        Self {
            active: [false; 2],
            shared: FxKnob::Insert,
            implicit: false,
        }
    }

    pub(super) fn any(&self) -> bool {
        self.active[0] || self.active[1]
    }
}

impl Controls {
    /// A strip outside the FX bank always controls its filter.
    pub(crate) fn fx_knobs(&self) -> [Option<FxKnob>; 2] {
        [0, 1].map(|i| {
            self.modes.active[i].then_some(if self.fx.route == ROUTES[i] {
                self.modes.shared
            } else {
                FxKnob::Insert
            })
        })
    }

    pub(crate) fn enter_fx(&mut self, i: usize) {
        if !self.modes.any() {
            self.fx.route = ROUTES[i];
        }
        if !self.modes.active[i] {
            self.decks[i].select_insert(Channel::Filter);
            self.modes.active[i] = true;
        }
        self.fx.enabled = true;
        #[cfg(feature = "browser")]
        if self.browser.open {
            self.browser.home();
        }
        if self.bank == Bank::Mix {
            self.bank = Bank::Fx;
            self.modes.implicit = true;
        }
    }

    pub(crate) fn fx_pad(&mut self, i: usize, pad: FxPad) {
        // A reconnection may have missed the selector itself.
        self.enter_fx(i);
        match pad {
            FxPad::One | FxPad::Two => {
                self.decks[i].select_insert(if pad == FxPad::One {
                    Channel::Filter
                } else {
                    Channel::Reverb
                });
                if self.fx.route == ROUTES[i] {
                    self.modes.shared = FxKnob::Insert;
                }
            }
            FxPad::Three | FxPad::Four => {
                self.fx.route = ROUTES[i];
                self.modes.shared = if pad == FxPad::Three {
                    FxKnob::Depth
                } else {
                    FxKnob::Interval
                };
            }
        }
    }

    pub(crate) fn leave_fx(&mut self, i: usize) {
        if !self.modes.active[i] {
            return;
        }
        self.modes.active[i] = false;
        self.decks[i].select_insert(Channel::Filter);
        if !self.modes.any() {
            self.modes.shared = FxKnob::Insert;
            self.fx.enabled = false;
            if self.modes.implicit {
                self.dismiss_fx();
            }
        } else if self.fx.route == ROUTES[i] {
            self.fx.route = if i == 0 { Route::B } else { Route::A };
            self.modes.shared = FxKnob::Insert;
        }
    }

    pub(crate) fn dismiss_fx(&mut self) {
        self.bank = Bank::Mix;
        self.modes.implicit = false;
    }

    /// Give control back to the panel without disturbing the live mix.
    #[cfg(any(target_os = "none", test))]
    pub(crate) fn detach_fx(&mut self) {
        self.modes = FxModes::new();
    }
}
