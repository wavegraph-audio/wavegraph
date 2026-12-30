//! External controller gestures for the two decks.
//!
//! CPU0 applies packets in arrival order, independent of the panel's focus
//! and effect bank. Markers use the last audible source positions. Wheel
//! motion accumulates between render blocks, so a burst preserves every turn.

use crate::{
    Status,
    controls::{Beat, Channel, Controls, FxKnob, Route, Settings},
};
use wavegraph_controller::{
    Control, Deck, Gesture, Jog, Mapping,
    buttons::Rate,
    panel::{Buttons, FxPad, FxSelector, Input},
    usb_midi,
};
use wavegraph_dj_core::{Jump, Key, tempo};

#[derive(Default)]
pub(crate) struct Surface {
    pub mapping: Option<&'static Mapping>,
    #[cfg(any(target_os = "none", test))]
    pub edited: Option<(usize, Key, Option<u64>)>,
    strips: [Strip; 2],
}

#[derive(Default)]
struct Strip {
    fx_down: Option<u32>,
    rim_at: u32,
    /// Fraction of a player quarter tick, in units of 1 / ticks per turn.
    remainder: i32,
    /// Last physical tempo value, in the same units as Settings.pitch.
    fader: Option<i16>,
    /// Last physical FILTER position, independent of its selected target.
    knob: Option<u8>,
    /// Signed interval travel, with FX_TRAVEL units per step.
    beat_travel: i16,
    /// A short dark interval acknowledges a retrigger on an occupied pad.
    flash: Option<(u8, u32)>,
}

fn position(d: &Settings, status: &Status, i: usize) -> u64 {
    // Several MIDI events can arrive in one radio poll. Until the new
    // block reaches the DAC, never stamp a pad with the old track's head.
    if status.revisions[i] == d.cue {
        status.positions[i]
    } else {
        d.seek
    }
}

fn jump(d: &mut Settings, action: Option<Jump>) {
    if let Some(j) = action {
        d.jump(j.target);
        d.playing = j.playing;
        d.bend = 0;
    }
}

// Number of MIDI counts for the full range of a shared FX control.
const FX_TRAVEL: i16 = 60;

/// Difference the scaled positions so single counts, missed messages,
/// and direction changes agree. Each count moves one or two units and
/// any 60 consecutive counts span exactly 100. No fractional edit can
/// leak into another pad. A larger move already reaches either limit.
fn fx_delta(previous: u8, value: u8) -> i8 {
    let units = |v: u8| i16::from(v).saturating_mul(100) / FX_TRAVEL;
    let movement = units(value).saturating_sub(units(previous));
    i8::try_from(movement.clamp(-100, 100)).expect("bounded FX movement")
}

impl Strip {
    fn turn_filter(&mut self, controls: &mut Controls, i: usize, value: u8) {
        let assignment = controls.fx_knobs()[i];
        let previous = self.knob.replace(value);
        let deck = &mut controls.decks[i];

        // Outside the FX bank, keep the physical filter's dry center.
        // Track this position too, so the first turn after a pad press
        // already has a reference even if the new target is far away.
        let Some(target) = assignment else {
            let cutoff = if deck.channel == Channel::Filter {
                &mut deck.amount
            } else {
                &mut deck.other_amount
            };
            let map = |v: u8| {
                if v <= 64 {
                    scale(64_u8.saturating_sub(v), 64, 50)
                        .cast_signed()
                        .saturating_neg()
                } else {
                    scale(v.saturating_sub(64), 63, 50).cast_signed()
                }
            };
            let next = map(value);
            let prior = previous.map_or(if *cutoff == 0 { 0 } else { next }, map);
            if (prior.min(next)..=prior.max(next)).contains(cutoff) {
                *cutoff = next;
            }
            return;
        };

        // Two absolute seven-bit samples give a signed movement in
        // -127..=127. After reconnect we need one sample to establish
        // position. Never turn a pad press or a repeated CC into an edit.
        let Some(previous) = previous else {
            return;
        };
        let delta = fx_delta(previous, value);
        let unit = controls.fx.unit_mut(Route::DECKS[i]);
        match target {
            FxKnob::Insert if deck.channel == Channel::Reverb => deck.adjust_inserts(0, delta),
            FxKnob::Insert => deck.adjust_inserts(delta, 0),
            FxKnob::Depth => {
                unit.depth = fm1_controls::turn_bounded(unit.depth, delta, 1, 0..=100);
            }
            FxKnob::Interval => {
                // Intervals have fewer steps. Accumulate raw counts
                // until the selected algorithm crosses a whole step.
                let max = unit.max_division();
                let counts = i16::from(value).saturating_sub(i16::from(previous));
                let movement = counts.saturating_mul(i16::from(max));
                let travel = self.beat_travel.saturating_add(movement);
                let steps = i8::try_from(travel / FX_TRAVEL).expect("bounded interval");
                unit.division = fm1_controls::turn_bounded(unit.division, steps, 1, 0..=max);
                self.beat_travel = match unit.division {
                    0 if travel < 0 => 0,
                    n if n == max && travel > 0 => 0,
                    _ => travel % FX_TRAVEL,
                };
            }
        }
    }

    fn tempo(&mut self, d: &mut Settings, value: u8, synced: bool) {
        let next = tempo(value, 80);
        // Remember movement even while the link owns both tempos. A
        // crossing during sync must not count as pickup after unlinking.
        let previous = self.fader.replace(next).unwrap_or(next);

        // A knob edit or reconnect can leave the fader on the wrong
        // side of the active tempo. Accept either an exact match or a
        // crossing so a skipped MIDI step cannot make pickup impossible.
        if !synced && (previous.min(next)..=previous.max(next)).contains(&d.pitch) {
            d.pitch = next;
        }
    }

    fn jog(&mut self, d: &mut Settings, mapping: &Mapping, shifted: bool, gesture: Jog, now: u32) {
        // Count quarter ticks so a paused rim has four times the top's
        // resolution. Shift searches at four times normal top speed.
        let (ticks, scale) = match gesture {
            Jog::Touch(held) => {
                if d.hold != held {
                    d.jog_ms = None;
                }
                d.hold = held;
                if held {
                    d.beat_loop = None;
                    d.bend = 0;
                }
                return;
            }
            Jog::Ring(0) | Jog::Top(0) => return,
            Jog::Ring(n) | Jog::Top(n) if shifted => (n, 16),
            Jog::Top(n) => (n, 4),
            Jog::Ring(n) if d.hold || !d.playing => (n, 1),
            Jog::Ring(n) => {
                // The desktop platter adds 1.2% per tick. Limit DJFM to
                // the same momentary 4% bend as the panel keys.
                self.tick(d, now);
                d.bend = d.bend.saturating_add(n.saturating_mul(12)).clamp(-40, 40);
                self.rim_at = now;
                return;
            }
        };
        d.bend = 0;
        d.beat_loop = None;
        let delta = i32::from(ticks).saturating_mul(scale);
        d.jog = d.jog.wrapping_add(self.displacement(mapping, delta));
    }

    // The player measures one turn in 248 * 4 quarter ticks. A controller
    // with N ticks per turn contributes 248/N player units per scaled
    // controller unit. Round to the nearest quarter tick and carry the
    // signed error so a burst travels as far as the same individual steps.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "At most 64 * 16 steps, nonzero u16 resolution, and at most half a tick carried."
    )]
    fn displacement(&mut self, mapping: &Mapping, delta: i32) -> i32 {
        let n = i32::from(mapping.jog_ticks_per_turn());
        let total = delta * 248 + self.remainder;
        let whole = (total + n / 2).div_euclid(n);
        self.remainder = total - whole * n;
        whole
    }

    fn tick(&mut self, d: &mut Settings, now: u32) {
        if self
            .flash
            .is_some_and(|(_, start)| now.wrapping_sub(start) >= 8)
        {
            self.flash = None;
        }
        // The rim bends only for the lifetime of a packet burst.
        // Unlike the platter top there is no inertial release ramp.
        if !d.playing || now.wrapping_sub(self.rim_at) >= 6 {
            d.bend = 0;
        }
    }
}

/// A turn at 33 1/3 rpm takes 1.8 s. At 5x, each tick spans
/// 9 seconds divided by the controller's ticks per turn.
/// Round per packet. Only forward motion spends decoded read-ahead.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Signed seven-bit counts, at most 48 kHz."
)]
fn search(mapping: &Mapping, head: u64, ticks: i8, last: Option<u32>, rate48: bool) -> u64 {
    let rate = if rate48 { 48_000 } else { 44_100 };
    let n = i64::from(mapping.jog_ticks_per_turn());
    let distance = (i64::from(ticks.unsigned_abs()) * rate * 9 + n / 2) / n;
    let target = head.saturating_add_signed(distance * i64::from(ticks.signum()));
    if ticks <= 0 {
        return target;
    }
    // A short queue or an earlier pending cue must never turn a
    // forward motion into a rewind or issue another identical jump.
    let limit = last.map_or(head, u64::from);
    target.min(limit.max(head))
}

// Map [0, span] to [0, limit] with nearest rounding. MIDI spans are
// 63, 64, or 127. The largest numerator is 127 * 128 + 63.
#[allow(clippy::arithmetic_side_effects, reason = "Bounded MIDI scaling.")]
fn scale(value: u8, span: u8, limit: u8) -> u8 {
    let span = u16::from(span);
    let n = u16::from(value) * u16::from(limit) + span / 2;
    u8::try_from(n / span).expect("at most unity")
}

pub(crate) fn crossfade(c: &mut Controls, position: u8) {
    // Keep the near deck at unity. The far deck ramps linearly from
    // silence at its opposite stop to Q7 unity at the center detent.
    c.crossfader = position;
    let [a, b] = &mut c.decks;
    a.cross = scale(127_u8.saturating_sub(position).min(63), 63, 128);
    b.cross = scale(position.min(64), 64, 128);
}

impl Surface {
    #[cfg(test)]
    pub(crate) fn mix_ultra() -> Self {
        Self {
            mapping: Some(crate::radio::Peer::mix_ultra().mapping),
            ..Self::default()
        }
    }

    fn held_fx(&mut self, controls: &mut Controls, now: u32) {
        for strip in &mut self.strips {
            // The panel clock runs at 100 Hz. Forget the gesture once it
            // fires so reopening the pane while still holding works.
            if strip
                .fx_down
                .is_some_and(|start| now.wrapping_sub(start) >= 60)
            {
                strip.fx_down = None;
                controls.dismiss_fx();
            }
        }
    }

    /// Only cable zero carries the controller's three-byte MIDI messages.
    /// Browse and Load address the USB list independently of the live mixer.
    pub(crate) fn apply(
        &mut self,
        controls: &mut Controls,
        status: Status,
        packet: [u8; 4],
        now: u32,
    ) -> bool {
        let (Some(mapping), Some((0, message))) = (self.mapping, usb_midi::decode(packet)) else {
            return false;
        };
        let buttons = self.buttons(controls, &status);
        let Some(gesture) = mapping.decode(&buttons, message) else {
            if let Some((deck, pad)) = mapping.loop_pad_press(&buttons, message) {
                let i = deck.index();
                controls.load_indicator[i] = false;
                if !controls.cues[i].previewing() {
                    let d = &mut controls.decks[i];
                    let at = position(d, &status, i);
                    d.toggle_loop(pad, at, crate::stream::bounds(i, d.playing).1);
                }
                return true;
            }
            if let Some((deck, pad)) = mapping.fx_selector_press(&buttons, message) {
                controls.load_indicator[deck.index()] = false;
                controls.select_beat(deck.index(), pad);
                return true;
            }
            return false;
        };
        // Keep the mixer live during the greeting. Only a visible
        // library can consume the browser encoder or a Load press.
        if controls.startup.waiting()
            && matches!(
                gesture,
                Gesture::Select
                    | Gesture::Back
                    | Gesture::Input(Input::Control(Control::Browse(_) | Control::Load(_)))
            )
        {
            return true;
        }
        let control = match gesture {
            Gesture::FxRelease(deck) => {
                self.held_fx(controls, now);
                self.strips[deck.index()].fx_down = None;
                return true;
            }
            Gesture::LeaveFx(deck) => {
                controls.load_indicator[deck.index()] = false;
                self.strips[deck.index()].beat_travel = 0;
                self.strips[deck.index()].fx_down = None;
                controls.leave_fx(deck.index());
                return true;
            }
            Gesture::Select => {
                controls.browser.select();
                return true;
            }
            Gesture::Back => {
                controls.browser.back();
                return true;
            }
            Gesture::Input(Input::Control(control)) => control,
            Gesture::Input(Input::Sync(deck)) => {
                controls.toggle_sync(deck.index());
                return true;
            }
            Gesture::Input(Input::FxPad(deck, pad)) => {
                let i = deck.index();
                controls.load_indicator[i] = false;
                if pad != FxPad::Four || controls.fx_knobs()[i] != Some(FxKnob::Interval) {
                    self.strips[i].beat_travel = 0;
                }
                controls.fx_pad(i, pad);
                return true;
            }
        };
        let decks = &mut controls.decks;
        match control {
            Control::PlayPause(deck)
            | Control::Stutter(deck)
            | Control::Cue(deck, _)
            | Control::Rewind(deck)
            | Control::HotCue { deck, .. }
            | Control::HotCueRelease { deck, .. }
            | Control::Jog { deck, .. } => {
                let i = deck.index();
                // A release can belong to the previous track. A touch
                // counts even when the paused needle never moves.
                if !matches!(
                    control,
                    Control::Cue(_, false)
                        | Control::HotCueRelease { .. }
                        | Control::Jog {
                            gesture: Jog::Touch(false) | Jog::Ring(0) | Jog::Top(0),
                            ..
                        }
                ) {
                    controls.load_indicator[i] = false;
                }
                let d = &mut decks[i];
                // The button layout already gated transport presses.
                // A wheel release still has to lift a hand after eject.
                if !d.loaded()
                    && matches!(control, Control::Jog { gesture, .. } if gesture != Jog::Touch(false))
                {
                    return true;
                }
                let at = position(d, &status, i);
                let cues = &mut controls.cues[i];
                #[cfg(any(target_os = "none", test))]
                let old = match control {
                    Control::Cue(_, true) if d.usb => Some((Key::Master, cues.master())),
                    Control::HotCue { slot, .. } if d.usb => Some((Key::Pad(slot), cues.hot(slot))),
                    _ => None,
                };
                let strip = &mut self.strips[i];
                let action = match control {
                    Control::PlayPause(_) => {
                        d.playing = cues.play(d.playing);
                        d.bend = 0;
                        None
                    }
                    Control::Cue(_, true) => cues.press(Key::Master, d.playing, at),
                    Control::Cue(_, false) => cues.release(Key::Master),
                    Control::Stutter(_) => {
                        cues.cancel();
                        Some(Jump {
                            target: cues.master().unwrap_or(0),
                            playing: true,
                        })
                    }
                    Control::Rewind(_) => {
                        cues.cancel();
                        Some(Jump {
                            target: 0,
                            playing: false,
                        })
                    }
                    Control::HotCue {
                        slot, clear: true, ..
                    } => {
                        strip.flash = None;
                        cues.clear(slot)
                    }
                    Control::HotCue { slot, .. } => {
                        let recall = cues.press(Key::Pad(slot), d.playing, at);
                        if recall.is_some() {
                            strip.flash = Some((slot, now));
                        }
                        recall
                    }
                    Control::HotCueRelease { slot, .. } => cues.release(Key::Pad(slot)),
                    Control::Jog {
                        shifted: true,
                        gesture: Jog::Ring(n) | Jog::Top(n),
                        ..
                    } if d.usb && n != 0 => {
                        // A queue still priming a cue may contain only
                        // decoder warmup. Wait for a playable window.
                        if n > 0 && d.usb_audio != crate::stream::State::Ready {
                            return true;
                        }
                        let (last, rate48) = crate::stream::bounds(i, d.playing);
                        let target = search(mapping, at, n, last, rate48);
                        (target != at).then_some(Jump {
                            target,
                            playing: d.playing,
                        })
                    }
                    Control::Jog {
                        gesture, shifted, ..
                    } => {
                        strip.jog(d, mapping, shifted, gesture, now);
                        None
                    }
                    _ => unreachable!(),
                };
                #[cfg(any(target_os = "none", test))]
                if let Some((key, before)) = old {
                    let after = match key {
                        Key::Master => cues.master(),
                        Key::Pad(slot) => cues.hot(slot),
                    };
                    if after != before {
                        self.edited = Some((i, key, after));
                    }
                }
                jump(d, action);
                if !matches!(control, Control::Jog { .. }) {
                    controls.follow_transport();
                }
            }
            Control::Fx(deck) => {
                controls.load_indicator[deck.index()] = false;
                controls.enter_fx(deck.index());
                self.strips[deck.index()].fx_down = Some(now);
            }
            Control::Tempo(deck, value) => {
                controls.load_indicator[deck.index()] = false;
                let synced = controls.sync_active();
                self.strips[deck.index()].tempo(&mut controls.decks[deck.index()], value, synced)
            }
            Control::Eq(deck, band, value) => {
                controls.load_indicator[deck.index()] = false;
                decks[deck.index()].eq[band.index()] =
                    scale(value, 127, 24).cast_signed().saturating_sub(12);
            }
            Control::Filter(deck, value) => {
                controls.load_indicator[deck.index()] = false;
                self.strips[deck.index()].turn_filter(controls, deck.index(), value);
            }
            Control::Volume(deck, value) => {
                controls.load_indicator[deck.index()] = false;
                decks[deck.index()].gain = scale(value, 127, 100);
            }
            Control::Crossfader(value) => {
                // Only a moving controller fader takes focus from PRESETS.
                // MIDI 61..=66 all round to the center pixel on the USB
                // rail. Keep focus there without flattening the gain curve.
                if value != controls.crossfader {
                    controls.focus = match value {
                        0..=60 => 0,
                        61..=66 => controls.focus,
                        _ => 1,
                    };
                    crossfade(controls, value);
                }
            }
            Control::Browse(ticks) => controls.browser.browse(ticks),
            Control::Load(deck) => controls.browser.pick(deck, decks[deck.index()].playing),
            _ => return false,
        }
        true
    }

    pub(crate) fn tick(&mut self, controls: &mut Controls, now: u32) {
        self.held_fx(controls, now);
        for ((strip, d), cues) in self
            .strips
            .iter_mut()
            .zip(&mut controls.decks)
            .zip(&mut controls.cues)
        {
            if !d.playing {
                cues.cancel();
            }
            strip.tick(d, now);
        }
    }

    /// A gap can swallow both releases and fader movements. Restore
    /// held previews and require pickup again, preserving the mix.
    pub(crate) fn release(&mut self, controls: &mut Controls) {
        for ((strip, d), cues) in self
            .strips
            .iter_mut()
            .zip(&mut controls.decks)
            .zip(&mut controls.cues)
        {
            let release = cues.disconnect();
            if d.playing {
                jump(d, release);
            }
            *strip = Strip::default();
            d.hold = false;
            d.jog_ms = None;
            d.bend = 0;
        }
    }

    /// Derive bindings and indications from the same transport and mixer
    /// state. Rebuild at input time as well as on the slower feedback tick.
    pub(crate) fn buttons(&self, controls: &Controls, status: &Status) -> Buttons {
        let mut buttons = Buttons::default();
        let selectors = Route::DECKS.map(|route| match controls.fx.unit(route).beat {
            Beat::Echo => Some(FxSelector::Five),
            Beat::Flanger => Some(FxSelector::Six),
            Beat::Spiral => Some(FxSelector::Seven),
            Beat::Slicer => Some(FxSelector::Eight),
        });
        buttons.bind_fx_selectors(selectors);
        buttons.bind_loop_pads(controls.decks.each_ref().map(Settings::loop_pad));
        let linked = controls.sync_active();
        for deck in [Deck::A, Deck::B] {
            let i = deck.index();
            let d = &controls.decks[i];
            let row = &mut buttons[deck];
            row.fx = Some(match controls.fx_knobs()[i] {
                Some(FxKnob::Insert) if d.channel == Channel::Reverb => FxPad::Two,
                None | Some(FxKnob::Insert) => FxPad::One,
                Some(FxKnob::Depth) => DEPTH,
                Some(FxKnob::Interval) => INTERVAL,
            });
            if controls.can_request_sync() {
                row.sync.indicate(linked);
            }
            if !d.loaded() {
                continue;
            }

            // PLAY shows what will happen on release of a preview or
            // platter. CUE shows the marker while rolling and flashes
            // twice as fast as PLAY while paused away from the marker.
            let cues = &controls.cues[i];
            let light = row.play.register();
            if !d.playing || cues.previewing() {
                light.blink(Rate::Slow);
            }
            if d.playing {
                row.cue.indicate(cues.master().is_some());
            } else {
                let light = row.cue.register();
                if cues.master() != Some(position(d, status, i)) {
                    light.blink(Rate::Fast);
                }
            }
            for (slot, pad) in (0..).zip(&mut row.hot_cues) {
                let flashing = self.strips[i].flash.is_some_and(|(n, _)| n == slot);
                pad.indicate(cues.hot(slot).is_some() && !flashing);
            }
        }
        buttons
    }
}

const DEPTH: FxPad = FxPad::Three;
const INTERVAL: FxPad = FxPad::Four;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::Bank;
    use fm1_controls::{Button, Encoder};

    const STRIP_LAMPS: usize = (Buttons::LAMPS - 2) / 2;

    struct Rig {
        surface: Surface,
        controls: Controls,
        status: Status,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                surface: Surface::mix_ultra(),
                controls: Controls::new(),
                status: Status::default(),
            }
        }

        fn send(&mut self, packet: [u8; 4]) {
            assert!(
                self.surface
                    .apply(&mut self.controls, self.status, packet, 0)
            );
        }

        fn leds(&self) -> [[u8; 4]; Buttons::MAX_LAMPS] {
            let buttons = self.surface.buttons(&self.controls, &self.status);
            let feedback = self
                .surface
                .mapping
                .expect("test controller")
                .feedback(&buttons, self.status.ticks);
            let messages: [[u8; 3]; Buttons::MAX_LAMPS] =
                feedback.messages().try_into().expect("all Ultra lamps");
            messages.map(|m| usb_midi::encode(0, m).expect("valid Mix Ultra feedback"))
        }
    }

    #[test]
    fn eq_follows_focus_while_controller_fx_and_knobs_stay_on_their_strips() {
        let mut r = Rig::new();
        r.send([9, 0x97, 0x22, 127]);
        assert_eq!(
            (r.controls.bank, r.controls.editor, r.controls.focus),
            (Bank::Fx, Route::B, 0)
        );
        assert!(!r.controls.show_overview());
        let targets = r.controls.fx_knobs();
        r.send([11, 0xb1, 2, 0]);
        r.controls.apply(
            |_| false,
            |_| false,
            |e| i8::from(matches!(e, Encoder::Select | Encoder::Knob1)),
        );
        assert!(r.controls.eq_row);
        assert_eq!(r.controls.decks[0].eq, [-11, 0, 0]);
        r.send([11, 0xb0, 0, 127]);
        r.send([11, 0xb2, 3, 127]);
        r.controls
            .apply(|_| false, |_| false, |e| -i8::from(e == Encoder::Knob2));
        assert_eq!(r.controls.decks[1].eq, [0, 11, 0]);
        assert_eq!(r.controls.decks[0].eq, [-11, 0, 0]);
        assert_eq!(r.controls.fx_knobs(), targets);
        r.send([9, 0x92, 0x0f, 127]);
        assert_eq!(r.controls.bank, Bank::Mix);
        assert!(r.controls.show_overview());
        r.send([9, 0x97, 0x22, 127]);
        assert_eq!(r.controls.bank, Bank::Fx);
        assert!(!r.controls.eq_row);
    }

    #[test]
    fn even_a_stationary_platter_touch_dismisses_only_its_own_load_indicator() {
        let mut r = Rig::new();
        for i in 0..2 {
            assert!(r.controls.load_usb(i));
            r.controls.decks[i].usb_audio = crate::stream::State::Ready;
        }
        r.send([11, 0xb0, 0, 127]); // crossfader to B
        r.send([9, 0x91, 8, 0]); // release from the previous track
        assert_eq!(r.controls.load_indicator, [true, true]);
        r.send([9, 0x91, 8, 127]);
        r.send([9, 0x91, 8, 0]);
        assert_eq!(r.controls.load_indicator, [false, true]);
        assert!(!r.controls.decks[0].hold);
        assert!(r.controls.load_usb(0));
        r.send([11, 0xb2, 0, 64]); // B volume
        assert_eq!(r.controls.load_indicator, [true, false]);
    }

    #[test]
    fn only_known_controls_on_cable_zero_reach_the_fixed_records() {
        let mut r = Rig::new();
        for packet in [
            [0x19, 0x91, 7, 127],
            [8, 0x91, 7, 127],
            [9, 0x91, 7, 128],
            [9, 0x91, 7, 0],
            [9, 0x90, 1, 127],  // NEURAL MIX, next to BROWSER.
            [9, 0x91, 12, 127], // Headphone cue, not LOAD.
            [0x19, 0x90, 0, 127],
        ] {
            assert!(!r.surface.apply(&mut r.controls, r.status, packet, 0));
        }
        assert_eq!(r.controls, Controls::new());
    }

    #[test]
    fn ddj_pad_selection_cannot_open_the_ultra_browser() {
        for name in [b"DDJ-200".as_slice(), b"DDJ-FLX2"] {
            let mut r = Rig::new();
            r.surface.mapping = Some(Mapping::from_ble_name(name).expect("DDJ"));
            // The FLX2 selects Hot Cue with SHIFT + BEAT SYNC and pad 1.
            // The second press has the same address as the Ultra browser.
            for packet in [[9, 0x90, 0x5c, 127], [9, 0x90, 0, 127]] {
                assert!(!r.surface.apply(&mut r.controls, r.status, packet, 0));
            }
            assert_eq!(r.controls, Controls::new());
        }
    }

    #[test]
    fn playing_deck_is_protected_at_load_press() {
        use crate::browser::Command;

        let mut r = Rig::new();
        r.send([9, 0x90, 0, 127]);
        r.controls.decks[0].playing = true;
        r.send([9, 0x91, 13, 127]);
        r.send([9, 0x92, 13, 127]);
        assert_eq!(r.controls.browser.pop(), Some(Command::Playing(Deck::A)));
        assert_eq!(r.controls.browser.pop(), Some(Command::choose(Deck::B, 1)));
        assert!(r.controls.decks[0].playing);
    }

    #[test]
    fn browser_press_selects_and_load_buttons_address_their_own_decks() {
        use crate::browser::Command;

        let mut r = Rig::new();
        r.controls
            .apply(|_| false, |_| false, |e| i8::from(e == Encoder::Presets));
        r.send([9, 0x90, 0, 127]);
        assert!(r.controls.browser.open);
        assert_eq!(r.controls.browser.pop(), None);

        // Multiple messages may arrive in one BLE burst. Neither release
        // convention should duplicate a selection or send a second Back.
        for (status, key, expected) in [
            (0x90, 0, Command::Select),
            (0x93, 0, Command::Back),
            (0x91, 13, Command::choose(Deck::A, 1)),
            (0x92, 13, Command::choose(Deck::B, 1)),
        ] {
            r.send([9, status, key, 127]);
            for release in [[9, status, key, 0], [8, status & 0xef, key, 64]] {
                assert!(!r.surface.apply(&mut r.controls, r.status, release, 0));
            }
            assert_eq!(r.controls.browser.pop(), Some(expected));
            assert_eq!(r.controls.browser.pop(), None);
        }
        assert_eq!(r.controls.focus, 1);
        assert_eq!(r.controls.decks, Controls::new().decks);
    }

    #[test]
    fn deck_faders_leave_panel_selection_and_effect_edits_live() {
        let mut r = Rig::new();
        r.controls.apply(
            |b| b == Button::Fx,
            |_| false,
            |e| {
                i8::from(matches!(
                    e,
                    Encoder::Presets | Encoder::Algorithm | Encoder::Knob1
                ))
            },
        );
        r.send([11, 0xb1, 8, 64]);
        r.send([11, 0xb2, 8, 64]);
        for (v, pitch, gain) in [
            (0, 80, 0),
            (63, 1, 50),
            (64, 0, 50),
            (65, -1, 51),
            (127, -80, 100),
        ] {
            r.send([11, 0xb1, 8, v]);
            r.send([11, 0xb2, 0, v]);
            assert_eq!(r.controls.decks[0].pitch, pitch);
            assert_eq!(r.controls.decks[1].gain, gain);
        }
        r.send([11, 0xb2, 8, 32]);
        r.send([11, 0xb1, 0, 127]);
        r.send([9, 0x91, 7, 127]);
        r.controls
            .apply(|_| false, |_| false, |e| i8::from(e == Encoder::Algorithm));
        let [a, b] = r.controls.decks;
        assert_eq!(r.controls.focus, 0);
        assert_eq!(r.controls.editor, Route::B);
        assert_eq!((a.pitch, a.gain, a.playing), (-80, 100, true));
        assert_eq!((b.pitch, b.gain, b.playing), (40, 100, false));
        assert_eq!((r.controls.edited_fx().beat, b.amount), (Beat::Flanger, 2));

        for (v, focus, gains) in [
            (0, 0, [128, 0]),
            (32, 0, [128, 64]),
            (64, 0, [128, 128]),
            (96, 1, [63, 128]),
            (127, 1, [0, 128]),
        ] {
            r.send([11, 0xb0, 0, v]);
            assert_eq!(r.controls.crossfader, v);
            assert_eq!(r.controls.decks.map(|d| d.cross), gains);
            assert_eq!(r.controls.focus, focus);
            assert_eq!(r.controls.editor, Route::B);
        }
    }

    #[test]
    fn controller_crossfader_follows_the_mix_without_stealing_manual_focus_at_rest() {
        let mut r = Rig::new();
        for (position, side) in [(67, 1), (60, 0), (127, 1), (0, 0)] {
            r.send([11, 0xb0, 0, position]);
            assert_eq!(r.controls.focus, side);
            for center in 61..=66 {
                r.send([11, 0xb0, 0, center]);
                assert_eq!(r.controls.focus, side);
                assert_eq!(r.controls.crossfader, center);
            }
        }
        r.send([11, 0xb0, 0, 96]);
        r.controls
            .apply(|_| false, |_| false, |e| -i8::from(e == Encoder::Presets));
        r.send([11, 0xb0, 0, 96]);
        assert_eq!(r.controls.focus, 0);

        r.send([11, 0xb0, 0, 97]);
        assert_eq!(r.controls.focus, 1);
        assert_eq!(r.controls.running(), [false, false]);
        r.controls.apply(|b| b == Button::Play, |_| false, |_| 0);
        assert_eq!(r.controls.running(), [false, true]);
        r.send([11, 0xb0, 0, 0]);
        assert_eq!(r.controls.focus, 0);
        assert_eq!(r.controls.running(), [false, true]);
    }

    #[test]
    fn focus_tracks_solo_playback_and_preserves_manual_choices_between_edges() {
        let mut r = Rig::new();
        let a = [9, 0x91, 7, 127];
        let b = [9, 0x92, 7, 127];
        r.send(b);
        assert_eq!(r.controls.focus, 1);
        r.send(a);
        assert_eq!(r.controls.focus, 1);
        r.send(b);
        assert_eq!(r.controls.focus, 0);
        r.controls
            .apply(|_| false, |_| false, |e| i8::from(e == Encoder::Presets));
        r.send([11, 0xb1, 1, 50]);
        r.send([9, 0x92, 6, 127]);
        r.send([9, 0x92, 6, 127]);
        r.send([8, 0x82, 6, 0]);
        assert_eq!(r.controls.focus, 1);
        r.send(b);
        r.send(b);
        assert_eq!(r.controls.focus, 0);
    }

    #[test]
    fn cue_previews_latch_on_play_and_shift_rewinds_without_erasing_the_marker() {
        let mut r = Rig::new();
        let marker = (83_u64 << 32) | 123;
        r.status.positions[1] = marker;
        let down = [9, 0x92, 6, 127];
        let up = [8, 0x85, 6, 64];
        r.status.ticks = 20;
        assert_eq!(r.leds()[STRIP_LAMPS + 1], [9, 0x92, 6, 0]);
        r.send(down);
        r.send(down);
        assert_eq!(r.leds()[STRIP_LAMPS + 1], [9, 0x92, 6, 127]);
        r.send(up);
        r.send(down);
        assert_eq!(r.leds()[STRIP_LAMPS], [9, 0x92, 7, 127]);
        r.send(up);
        assert!(!r.controls.decks[1].playing);
        assert_eq!(r.controls.decks[1].seek, marker);
        r.send(down);
        r.send([9, 0x92, 7, 127]);
        r.send(up);
        assert!(r.controls.decks[1].playing);
        r.send([9, 0x95, 6, 127]);
        assert_eq!(r.controls.decks[1].seek, 0);
        assert!(!r.controls.decks[1].playing);
        r.status.positions[1] = 0;
        r.send([9, 0x92, 7, 127]);
        r.send(down);
        assert_eq!(r.controls.decks[1].seek, marker);
        assert!(!r.controls.decks[1].playing);
    }

    #[test]
    fn loop_bank_latches_on_the_playing_strip_and_returns_to_the_live_head() {
        let mut r = Rig::new();
        for i in 0..2 {
            assert!(r.controls.load_usb(i));
            r.controls.decks[i].usb_audio = crate::stream::State::Ready;
            r.status.revisions[i] = r.controls.decks[i].cue;
            r.controls.set_bpm(i, 12_000);
        }
        r.status.positions = [32_001, 13_579];
        r.send([9, 0x91, 16, 127]);
        r.send([9, 0x96, 0x13, 127]);
        assert_eq!(r.controls.decks[0].loop_pad(), None);
        for d in &mut r.controls.decks {
            d.playing = true;
        }
        r.send([9, 0x96, 0x13, 127]);
        r.send([9, 0x97, 0x17, 127]);
        let span = r.controls.decks[0].beat_loop.expect("one beat on A");
        assert_eq!((span.start, span.end.get()), (32_001, 54_051));
        assert!(r.leds().contains(&[9, 0x96, 0x13, 127]));
        assert!(r.leds().contains(&[9, 0x97, 0x17, 127]));
        // Release, switching banks, and pitch changes do not shift a loop.
        r.surface
            .apply(&mut r.controls, r.status, [8, 0x86, 0x13, 64], 0);
        r.send([9, 0x96, 0x21, 127]);
        r.controls.decks[0].pitch = 80;
        assert_eq!(r.controls.decks[0].beat_loop, Some(span));
        r.status.positions[0] = 40_000;
        r.send([9, 0x96, 0x10, 127]);
        let shorter = r.controls.decks[0].beat_loop.expect("eighth beat");
        assert_eq!((shorter.start, shorter.end.get()), (40_000, 42_756));
        assert!(r.leds().contains(&[9, 0x96, 0x13, 0]));
        r.send([9, 0x96, 0x10, 127]);
        assert!(r.leds().contains(&[9, 0x96, 0x10, 0]));
        assert_eq!(r.controls.decks[0].cue, r.status.revisions[0]);
        assert!(r.controls.decks[0].playing);
        assert_eq!(r.controls.decks[1].loop_pad(), Some(7));
        r.controls.decks[1].jump(0);
        assert_eq!(r.controls.decks[1].loop_pad(), None);
    }

    #[test]
    fn hot_cues_recall_the_full_head_and_update_only_the_addressed_led() {
        let mut r = Rig::new();
        let initial = r.leds();
        let marker = (127_u64 << 32) | 0x7654_3210;
        r.status.positions[0] = marker;
        r.send([9, 0x96, 7, 127]);
        r.send([9, 0x97, 0, 127]);
        r.send([8, 0x86, 7, 64]);
        r.send([9, 0x97, 0, 0]);
        assert!(r.controls.decks.iter().all(|d| !d.playing));
        r.status.positions[0] = 0;
        let mut expected = initial;
        expected[9] = [9, 0x96, 7, 127];
        expected[STRIP_LAMPS + 2] = [9, 0x97, 0, 127];
        assert_eq!(r.leds(), expected);

        r.send([9, 0x91, 6, 127]);
        r.send([9, 0x96, 7, 127]);
        r.send([9, 0x91, 6, 0]);
        assert_eq!(r.leds()[9][3], 0);
        r.surface.tick(&mut r.controls, 8);
        assert_eq!(r.leds()[9][3], 127);
        r.send([9, 0x91, 7, 127]);
        r.send([9, 0x96, 7, 0]);
        r.send([9, 0x96, 15, 127]);
        assert_eq!(r.controls.decks[0].seek, marker);
        assert!(r.controls.decks[0].playing);
        assert_eq!(r.leds()[9], [9, 0x96, 7, 0]);
        assert_eq!(r.leds()[STRIP_LAMPS + 2], [9, 0x97, 0, 127]);
    }

    #[test]
    fn ddj_turns_preserve_fractional_motion_per_deck_across_reversals() {
        for name in [b"DDJ-200".as_slice(), b"DDJ-FLX2"] {
            let mut r = Rig::new();
            r.surface.mapping = Some(Mapping::from_ble_name(name).expect("DDJ"));
            // A single top step is 7.75 quarter ticks. The two strips
            // carry independent rounding errors for opposite directions.
            for _ in 0..128 {
                r.send([11, 0xb0, 0x22, 65]);
                r.send([11, 0xb1, 0x22, 63]);
            }
            assert_eq!(r.controls.decks.map(|d| d.jog), [248 * 4, -248 * 4]);
            for _ in 0..2 {
                r.send([11, 0xb0, 0x22, 0]);
                r.send([11, 0xb1, 0x22, 127]);
                r.send([11, 0xb1, 0x22, 65]);
            }
            assert_eq!(r.controls.decks.map(|d| d.jog), [0, 0]);
        }
    }

    #[test]
    fn platter_deltas_accumulate_and_rim_bends_release_across_clock_wrap() {
        let mut r = Rig::new();
        r.controls.decks[0].jog = i32::MAX;
        r.send([11, 0xb1, 9, 1]);
        assert_eq!(r.controls.decks[0].jog, i32::MIN);
        r.send([11, 0xb1, 10, 2]);
        r.send([11, 0xb4, 9, 127]);
        assert_eq!(r.controls.decks[0].jog, i32::MIN.wrapping_sub(8));
        r.send([9, 0x92, 7, 127]);
        r.send([9, 0x92, 8, 127]);
        r.send([11, 0xb2, 9, 127]);
        r.send([11, 0xb5, 10, 2]);
        r.send([9, 0x95, 8, 0]);
        let b = r.controls.decks[1];
        assert_eq!((b.jog, b.hold, b.playing), (31, false, true));

        let now = u32::MAX.wrapping_sub(3);
        assert!(
            r.surface
                .apply(&mut r.controls, r.status, [11, 0xb2, 9, 64], now)
        );
        for (elapsed, expected) in [(5, -40), (6, 0), (7, 0)] {
            r.surface.tick(&mut r.controls, now.wrapping_add(elapsed));
            assert_eq!(r.controls.decks[1].bend, expected);
        }
        assert_eq!(r.controls.decks[1].jog, 31);
    }

    #[test]
    fn a_gap_releases_touch_preview_and_bend_but_preserves_the_mix() {
        let mut r = Rig::new();
        r.send([9, 0x91, 6, 127]);
        r.send([9, 0x91, 6, 0]);
        r.send([9, 0x91, 6, 127]);
        assert!(r.controls.decks[0].playing);
        r.send([9, 0x91, 8, 127]);
        r.send([9, 0x92, 7, 127]);
        r.send([11, 0xb2, 9, 1]);
        r.send([11, 0xb2, 0, 64]);
        r.send([11, 0xb0, 0, 0]);
        assert_eq!(r.controls.decks[1].bend, 12);
        r.surface.release(&mut r.controls);
        let [a, b] = r.controls.decks;
        assert_eq!((a.hold, a.playing, b.playing), (false, false, true));
        assert_eq!((b.bend, b.gain), (0, 50));
        assert_eq!((r.controls.crossfader, a.cross, b.cross), (0, 128, 0));
        r.send([9, 0x91, 6, 127]);
        assert!(r.controls.decks[0].playing);
    }

    #[test]
    fn a_late_cue_release_respects_panel_rewind_and_play() {
        for buttons in [&[Button::Rec, Button::Play][..], &[Button::Play]] {
            let mut r = Rig::new();
            r.send([9, 0x91, 6, 127]);
            r.send([9, 0x91, 6, 0]);
            r.send([9, 0x91, 6, 127]);
            assert!(r.controls.cues[0].previewing());
            for button in buttons {
                r.controls.apply(|b| b == *button, |_| false, |_| 0);
                r.surface.tick(&mut r.controls, 0);
            }
            r.send([8, 0x81, 6, 0]);
            assert!(r.controls.decks[0].playing);
        }
    }

    #[test]
    fn tempo_waits_for_pickup_after_panel_changes_and_gaps() {
        let mut r = Rig::new();
        r.send([11, 0xb1, 8, 2]);
        assert_eq!(r.controls.decks[0].pitch, 0);
        r.send([11, 0xb1, 8, 66]);
        assert_eq!(r.controls.decks[0].pitch, -3);
        r.controls.apply(
            |_| false,
            |_| false,
            |e| if e == Encoder::Knob1 { 13 } else { 0 },
        );
        r.send([11, 0xb1, 8, 60]);
        assert_eq!(r.controls.decks[0].pitch, 10);
        r.send([11, 0xb1, 8, 55]);
        assert_eq!(r.controls.decks[0].pitch, 11);
        r.surface.release(&mut r.controls);
        r.send([11, 0xb1, 8, 127]);
        assert_eq!(r.controls.decks[0].pitch, 11);
    }

    #[test]
    fn sync_lights_only_after_both_stopped_tracks_have_tempos() {
        let mut r = Rig::new();
        for i in 0..2 {
            assert!(r.controls.load_usb(i));
            r.controls.decks[i].usb_audio = crate::stream::State::Ready;
        }
        r.controls.set_bpm(0, 12_720);
        let before = r.controls.decks;
        r.send([9, 0x92, 5, 127]);
        assert_eq!(
            r.controls.sync_notice.1,
            Some(crate::controls::SyncUnavailable::Analysis)
        );
        assert_eq!(r.controls.decks, before);
        for ch in [0x91, 0x92] {
            assert!(r.leds().contains(&[9, ch, 5, 0]));
        }

        r.controls.estimate_bpm(1, 12_000);
        r.send([9, 0x92, 5, 127]);
        assert_eq!(r.controls.sync_notice.1, None);
        assert_eq!(r.controls.decks.map(|d| d.playing), [false; 2]);
        assert_eq!(r.controls.decks.map(|d| d.pitch), [0, 60]);
        for ch in [0x91, 0x92] {
            assert!(r.leds().contains(&[9, ch, 5, 127]));
        }
    }

    #[test]
    fn stopped_sync_can_reverse_the_match_without_swapping_decks() {
        for follower in [0, 1] {
            let mut r = Rig::new();
            let other = follower ^ 1;
            for (i, bpm) in [(follower, 12_000), (other, 13_000)] {
                assert!(r.controls.load_usb(i));
                r.controls.decks[i].usb_audio = crate::stream::State::Ready;
                r.controls.decks[i].seek = u64::from(bpm);
                r.controls.set_bpm(i, bpm);
            }
            // The fallback follows the original fader at 121.8 BPM.
            r.controls.decks[follower].pitch = 15;
            let before = r.controls.decks;
            let focus = r.controls.focus;
            let channels = [0x91, 0x92];
            r.send([9, channels[follower], 5, 127]);
            assert_eq!(r.controls.sync_notice, (1, None));
            assert_eq!(r.controls.focus, focus);
            assert_eq!(r.controls.decks[follower].pitch, 15);
            assert_eq!(r.controls.decks[other].pitch, -63);
            for (i, deck) in r.controls.decks.iter().enumerate() {
                assert!(!deck.playing);
                assert_eq!((deck.cue, deck.seek), (before[i].cue, before[i].seek));
                assert_eq!(deck.fx_tempo().1, 12_180_000);
            }
            for ch in channels {
                assert!(r.leds().contains(&[9, ch, 5, 127]));
            }
            r.send([9, channels[other], 5, 127]);
            assert_eq!(r.controls.decks, before);
        }
    }

    #[test]
    fn stopped_sync_splits_pitch_and_restores_both_manual_settings() {
        // The middle pair requires exactly 62.5 detents each way. The
        // last pair has a single shared tempo at the two pitch limits.
        for (low, high, up, down, target) in [
            (12_000, 14_000, 77, -77, 12_923_077),
            (12_000, 13_600, 63, -63, 12_750_000),
            (11_500, 13_500, 80, -80, 12_420_000),
        ] {
            for (slow, fast) in [(0, 1), (1, 0)] {
                let mut r = Rig::new();
                for (i, bpm, pitch) in [(slow, low, 11), (fast, high, -8)] {
                    assert!(r.controls.load_usb(i));
                    r.controls.decks[i].usb_audio = crate::stream::State::Ready;
                    r.controls.decks[i].pitch = pitch;
                    r.controls.set_bpm(i, bpm);
                }
                let before = r.controls.decks;
                let focus = r.controls.focus;
                r.send([9, 0x91, 5, 127]);
                assert_eq!(r.controls.sync_notice, (1, None));
                assert_eq!(r.controls.focus, focus);
                assert_eq!(r.controls.decks[slow].pitch, up);
                assert_eq!(r.controls.decks[fast].pitch, down);
                for (i, bpm) in [(slow, low), (fast, high)] {
                    let deck = r.controls.decks[i];
                    assert!(!deck.playing);
                    assert_eq!(deck.fx_tempo(), (bpm, i64::from(target)));
                    // The motor uses the shared tempo, including the
                    // fraction that the displayed pitch cannot show.
                    for (rate48, unity) in [(false, 65_510.), (true, 71_303.)] {
                        let expected = unity * f64::from(target) / (1000. * f64::from(bpm));
                        assert!((f64::from(deck.source_step(rate48)) - expected).abs() <= 0.5);
                    }
                }
                for ch in [0x91, 0x92] {
                    assert!(r.leds().contains(&[9, ch, 5, 127]));
                }
                r.send([9, 0x92, 5, 127]);
                assert_eq!(r.controls.decks, before);
            }
        }
    }

    #[test]
    fn sync_uses_the_pressed_strip_and_waits_for_both_faders_to_pick_up_again() {
        let mut r = Rig::new();
        for channel in [0xb1, 0xb2] {
            r.send([11, channel, 8, 64]);
        }
        r.send([11, 0xb1, 8, 32]);
        r.send([11, 0xb2, 8, 80]);
        let rates = |r: &Rig| r.controls.decks.map(|d| d.tempo_rate());
        assert_eq!(rates(&r), [1040, 980]);

        // B follows A without selecting B. Both faders cross their old
        // positions while disabled and end up on the opposite sides.
        r.send([9, 0x92, 5, 127]);
        assert_eq!(r.controls.focus, 0);
        assert_eq!(rates(&r), [1040; 2]);
        r.send([11, 0xb1, 8, 127]);
        r.send([11, 0xb2, 8, 0]);
        assert_eq!(rates(&r), [1040; 2]);

        // Either press can unlink. Small movements on the wrong side
        // must not jump the mix as soon as the link drops.
        r.send([9, 0x91, 5, 127]);
        assert_eq!(rates(&r), [1040, 980]);
        r.send([11, 0xb1, 8, 120]);
        r.send([11, 0xb2, 8, 4]);
        assert_eq!(rates(&r), [1040, 980]);
        r.send([11, 0xb1, 8, 31]);
        r.send([11, 0xb2, 8, 82]);
        assert_eq!(rates(&r), [1041, 977]);
    }

    #[test]
    fn mixer_knobs_and_beat_fx_follow_the_physical_strip() {
        let mut r = Rig::new();
        let fx = r.controls.edited_fx();
        for (cc, value) in [(2, 127), (3, 0), (4, 64), (1, 0)] {
            r.send([11, 0xb2, cc, value]);
        }
        assert_eq!(r.controls.decks[1].eq, [12, -12, 0]);
        assert_eq!(r.controls.decks[1].amount, -50);
        assert_eq!(r.controls.decks[0], Controls::new().decks[0]);
        r.send([11, 0xb2, 1, 64]);
        assert_eq!(r.controls.decks[1].amount, 0);
        for (ch, note, route, enabled, bank) in [
            (0x91, 0x11, Route::A, [true, false], Bank::Fx),
            (0x92, 0x11, Route::B, [true, true], Bank::Fx),
            (0x92, 0x11, Route::B, [true, true], Bank::Fx),
            (0x91, 0x0f, Route::B, [false, true], Bank::Fx),
            (0x92, 0x10, Route::B, [false, false], Bank::Mix),
        ] {
            r.send([9, ch, note, 127]);
            if note == 0x11 {
                r.send([9, ch, note, 0]);
            }
            assert_eq!(r.controls.editor, route);
            assert_eq!(Route::DECKS.map(|d| r.controls.fx.unit(d).enabled), enabled);
            assert_eq!(r.controls.bank, bank);
            assert_eq!(r.controls.edited_fx().beat, fx.beat);
            assert_eq!(r.controls.focus, 0);
        }
    }

    #[test]
    fn manually_opened_fx_outlives_banks_and_dismissing_preserves_audio() {
        let mut r = Rig::new();
        let mut lights = crate::controls::PanelLights::default();
        // Sample the dark half of the FM-1 blink as the controller
        // changes the sound independently of the visible panel.
        let mut lit = |r: &Rig| r.controls.leds(&mut lights, 64).is_on(Button::Fx);
        r.controls.apply(|b| b == Button::Fx, |_| false, |_| 0);
        assert!(lit(&r));
        r.send([9, 0x91, 0x11, 127]);
        r.send([8, 0x81, 0x11, 0]);
        r.surface.tick(&mut r.controls, 60);
        assert!(r.controls.edited_fx().enabled);
        assert!(!lit(&r));
        r.controls.apply(|b| b == Button::Sel, |_| false, |_| 0);
        assert!(!r.controls.edited_fx().enabled);
        r.controls.apply(|b| b == Button::Sel, |_| false, |_| 0);
        assert!(r.controls.edited_fx().enabled);
        r.send([9, 0x91, 0x0f, 127]);
        assert_eq!(r.controls.bank, Bank::Fx);
        assert!(!r.controls.edited_fx().enabled);
        assert!(lit(&r));

        r.send([9, 0x92, 0x11, 127]);
        let live = r.controls.fx;
        r.controls.apply(|b| b == Button::Fx, |_| false, |_| 0);
        assert_eq!(r.controls.bank, Bank::Mix);
        assert_eq!(r.controls.fx, live);
        r.send([9, 0x92, 0x11, 127]);
        r.surface.tick(&mut r.controls, 59);
        assert_eq!(r.controls.bank, Bank::Fx);
        r.surface.tick(&mut r.controls, 60);
        assert_eq!(r.controls.bank, Bank::Mix);
        assert_eq!(r.controls.fx, live);
        r.controls.detach_fx();
        assert_eq!(r.controls.fx_knobs(), [None; 2]);
        assert_eq!(r.controls.fx, live);
        assert!(!lit(&r));
    }

    #[test]
    fn panel_editing_keeps_both_controller_targets_and_bypass_independent() {
        let mut r = Rig::new();
        r.send([9, 0x96, 0x22, 127]);
        r.send([9, 0x97, 0x23, 127]);
        let targets = [Some(FxKnob::Depth), Some(FxKnob::Interval)];
        assert_eq!(r.controls.fx_knobs(), targets);
        r.controls.apply(
            |_| false,
            |_| false,
            |e| match e {
                Encoder::Presets => -1,
                Encoder::Algorithm | Encoder::Knob4 => 2,
                _ => 0,
            },
        );
        assert_eq!(r.controls.edited_fx().division, 5);
        assert_eq!(r.controls.fx_knobs(), targets);
        for value in [0, 127] {
            r.send([11, 0xb1, 1, value]);
            r.send([11, 0xb2, 1, value]);
        }
        assert_eq!(r.controls.editor, Route::A);
        assert_eq!(r.controls.edited_fx().depth, 100);
        assert_eq!(r.controls.fx.unit(Route::B).division, 5);
        r.controls.apply(
            |b| b == Button::Sel,
            |_| false,
            |e| {
                if e == Encoder::Presets { 2 } else { 0 }
            },
        );
        assert!(r.controls.fx.master());
        assert_eq!(r.controls.fx_knobs(), targets);
        r.controls.apply(|b| b == Button::Fx, |_| false, |_| 0);
        r.send([9, 0x96, 0x23, 127]);
        assert_eq!(r.controls.bank, Bank::Fx);
        assert!(r.controls.fx.master());
        assert!(!r.controls.edited_fx().enabled);
        r.send([9, 0x91, 0x11, 127]);
        assert!(!r.controls.fx.master());
        assert!(r.controls.edited_fx().enabled);
        assert!(!r.controls.fx.unit(Route::B).enabled);
    }

    #[test]
    fn fx_selectors_follow_the_algorithm_without_stealing_the_filter_knob() {
        let mut r = Rig::new();
        r.send([9, 0x96, 0x21, 127]);
        r.send([9, 0x97, 0x22, 127]);
        let targets = r.controls.fx_knobs();
        let b = r.controls.fx.unit(Route::B);
        let mut a = r.controls.fx.unit(Route::A);
        r.send([9, 0x96, 0x25, 127]);
        a.beat = Beat::Flanger;
        assert_eq!(r.controls.edited_fx(), a);
        assert_eq!(r.controls.fx.unit(Route::B), b);
        assert_eq!(r.controls.fx_knobs(), targets);
        for message in [
            [9, 0x96, 0x21, 127],
            [9, 0x96, 0x24, 0],
            [9, 0x96, 0x25, 127],
            [9, 0x97, 0x22, 127],
            [9, 0x97, 0x24, 127],
            [9, 0x97, 0x25, 0],
        ] {
            assert!(r.leds().contains(&message));
        }

        // The selector row follows panel edits. Every algorithm can
        // keep a four-beat setting when selected from the controller.
        r.controls.fx.unit_mut(Route::A).beat = Beat::Slicer;
        assert!(r.leds().contains(&[9, 0x96, 0x27, 127]));
        for (note, beat) in [
            (0x24, Beat::Echo),
            (0x25, Beat::Flanger),
            (0x26, Beat::Spiral),
            (0x27, Beat::Slicer),
        ] {
            r.controls.fx.unit_mut(Route::A).division = 5;
            r.send([9, 0x96, note, 127]);
            let fx = r.controls.edited_fx();
            assert_eq!(fx.beat, beat);
            assert_eq!(fx.division, 5);
            for pad in 0x24..=0x27 {
                let velocity = if pad == note { 127 } else { 0 };
                assert!(r.leds().contains(&[9, 0x96, pad, velocity]));
            }
            assert_eq!(r.controls.fx.unit(Route::B), b);
            assert_eq!(r.controls.fx_knobs(), targets);
        }
        r.controls.fx.enable(Route::A, false);
        r.send([9, 0x96, 0x24, 127]);
        assert_eq!(r.controls.edited_fx().beat, Beat::Echo);
        assert!(!r.controls.edited_fx().enabled);
        assert_eq!(r.controls.fx_knobs(), targets);
        r.send([9, 0x97, 0x26, 127]);
        assert_eq!(r.controls.editor, Route::B);
        assert_eq!(r.controls.edited_fx().beat, Beat::Spiral);
        assert_eq!(r.controls.fx.unit(Route::A).beat, Beat::Echo);
    }

    #[test]
    fn shared_fx_turns_respond_to_each_count_and_reverse_exactly() {
        for start in 0..=67_u8 {
            let end = start + 60;
            let mut total = 0_i16;
            for v in start..end {
                let step = fx_delta(v, v + 1);
                assert!(matches!(step, 1 | 2));
                assert_eq!(fx_delta(v + 1, v), -step);
                total += i16::from(step);
            }
            assert_eq!(total, 100);
            assert_eq!(fx_delta(start, end), 100);
            assert_eq!(fx_delta(end, start), -100);
            assert_eq!(fx_delta(start, start), 0);
        }
    }

    #[test]
    fn flanger_spans_sixteen_beats_in_sixty_counts_without_pickup() {
        let mut r = Rig::new();
        r.send([11, 0xb1, 1, 85]);
        r.send([9, 0x96, 0x23, 127]);
        r.send([9, 0x96, 0x25, 127]);
        r.send([11, 0xb1, 1, 25]);
        assert_eq!(r.controls.edited_fx().division, 0);
        for value in 26..=84 {
            r.send([11, 0xb1, 1, value]);
        }
        assert_eq!(r.controls.edited_fx().division, 6);
        r.send([11, 0xb1, 1, 85]);
        assert_eq!(r.controls.edited_fx().division, 7);
        r.send([9, 0x96, 0x27, 127]);
        assert_eq!(r.controls.edited_fx().beat, Beat::Slicer);
        assert_eq!(r.controls.edited_fx().division, 5);
        assert_eq!(r.controls.fx_knobs()[0], Some(FxKnob::Interval));
        r.send([11, 0xb1, 1, 73]);
        assert_eq!(r.controls.edited_fx().division, 4);
    }

    #[test]
    fn fx_pads_edit_saved_values_by_relative_motion_on_each_strip() {
        let mut r = Rig::new();
        let check = |r: &Rig, selected: [u8; 2]| {
            let leds = r.leds();
            for (i, (channel, slot)) in [0x96, 0x97].into_iter().zip(selected).enumerate() {
                for k in 0..4_u8 {
                    assert_eq!(
                        leds[i * STRIP_LAMPS + 10 + usize::from(k)],
                        [9, channel, 0x20 + k, if slot == k { 127 } else { 0 }]
                    );
                }
            }
        };
        check(&r, [0, 0]);
        r.send([11, 0xb1, 1, 64]);
        r.send([11, 0xb2, 1, 64]);
        r.send([9, 0x96, 0x21, 127]);
        assert_eq!(r.controls.bank, Bank::Fx);
        assert!(r.controls.edited_fx().enabled);
        check(&r, [1, 0]);
        r.send([11, 0xb1, 1, 65]);
        assert_eq!(r.controls.decks[0].amount, 2);
        r.send([11, 0xb1, 1, 89]);
        r.send([9, 0x96, 0x20, 127]);
        check(&r, [0, 0]);
        r.send([11, 0xb1, 1, 88]);
        let d = r.controls.decks[0];
        assert_eq!(d.insert_amount(Channel::Filter), -2);
        assert_eq!(d.insert_amount(Channel::Reverb), 42);
        r.send([9, 0x96, 0x22, 127]);
        r.send([9, 0x97, 0x21, 127]);
        check(&r, [2, 1]);
        r.send([11, 0xb1, 1, 89]);
        assert_eq!(r.controls.edited_fx().route, Route::B);
        assert_eq!(r.controls.fx.unit(Route::A).depth, 37);
        r.send([11, 0xb2, 1, 124]);
        assert_eq!(r.controls.decks[1].amount, 100);
        r.send([11, 0xb2, 1, 123]);
        assert_eq!(r.controls.decks[1].amount, 99);

        // A panel edit changes the starting point, never the MIDI delta.
        r.controls.fx.unit_mut(Route::A).depth = 10;
        r.send([11, 0xb1, 1, 89]);
        assert_eq!(r.controls.fx.unit(Route::A).depth, 10);
        r.send([11, 0xb1, 1, 90]);
        assert_eq!(r.controls.fx.unit(Route::A).depth, 12);
        assert_eq!(r.controls.decks[0], d);

        r.send([9, 0x97, 0x23, 127]);
        check(&r, [2, 3]);
        for v in (112..=122).rev() {
            r.send([11, 0xb2, 1, v]);
        }
        assert_eq!(r.controls.edited_fx().division, 3);
        r.send([11, 0xb2, 1, 111]);
        assert_eq!(r.controls.edited_fx().division, 2);
        r.send([11, 0xb2, 1, 87]);
        assert_eq!(r.controls.edited_fx().division, 0);
        r.send([9, 0x96, 0x21, 127]);
        r.send([11, 0xb1, 1, 89]);
        assert_eq!(r.controls.decks[0].amount, 40);
        r.send([9, 0x91, 0x0f, 127]);
        assert_eq!(r.controls.decks[0].insert_amount(Channel::Filter), -2);
        assert_eq!(r.controls.decks[0].insert_amount(Channel::Reverb), 40);
        assert!(r.controls.edited_fx().enabled);
        assert_eq!(r.controls.editor, Route::B);
        check(&r, [0, 3]);
    }

    #[test]
    fn usb_main_cue_only_stages_changes_to_the_marker() {
        use crate::stream::State;
        let mut r = Rig::new();
        assert!(r.controls.load_usb(0));
        r.controls.decks[0].usb_audio = State::Ready;
        r.status.revisions[0] = r.controls.decks[0].cue;
        for pos in [0, 123_456] {
            r.status.positions[0] = pos;
            r.send([9, 0x91, 6, 127]);
            let edit = r.surface.edited.take();
            assert_eq!(edit, Some((0, Key::Master, Some(pos))));
            r.send([9, 0x91, 6, 0]);
            assert_eq!(r.surface.edited, None);
        }

        // Audition, release, and returning from live playback all leave
        // the stored marker intact and must not restart autosave.
        r.send([9, 0x91, 6, 127]);
        assert!(r.controls.cues[0].previewing());
        r.send([9, 0x91, 6, 0]);
        assert_eq!(r.surface.edited, None);
        r.controls.decks[0].usb_audio = State::Ready;
        r.controls.decks[0].playing = true;
        r.status.revisions[0] = r.controls.decks[0].cue;
        r.status.positions[0] = 456_789;
        r.send([9, 0x91, 6, 127]);
        assert_eq!(r.controls.decks[0].seek, 123_456);
        assert!(!r.controls.decks[0].playing);
        assert_eq!(r.surface.edited, None);
    }

    #[test]
    fn exported_pad_lights_previews_and_clears_like_a_local_usb_cue() {
        let mut r = Rig::new();
        assert!(r.controls.load_usb(1));
        r.controls.decks[1].usb_audio = crate::stream::State::Ready;
        r.status.revisions[1] = r.controls.decks[1].cue;
        let mut expected = r.leds();
        let mut points = [None; 8];
        points[7] = Some(1500);
        crate::hot_cues::Imported::from_ms(points, 48_000, 96_000).apply(&mut r.controls.cues[1]);
        expected[STRIP_LAMPS + 9] = [9, 0x97, 7, 127];
        assert_eq!(r.leds(), expected);
        r.send([9, 0x97, 7, 127]);
        assert!(r.controls.decks[1].playing);
        assert_eq!(r.controls.decks[1].seek, 72_000);
        r.send([9, 0x97, 7, 0]);
        assert!(!r.controls.decks[1].playing);
        assert_eq!(r.surface.edited, None);
        r.send([9, 0x97, 15, 127]);
        assert_eq!(r.surface.edited, Some((1, Key::Pad(7), None)));
        assert_eq!(r.leds()[STRIP_LAMPS + 9], [9, 0x97, 7, 0]);
    }

    #[test]
    fn usb_cue_points_are_owned_by_the_loaded_track() {
        use crate::stream::State;
        let mut r = Rig::new();
        r.controls.decks[0].usb = true;
        assert_eq!([r.leds()[0][3], r.leds()[1][3]], [0, 0]);
        assert!(
            !r.surface
                .apply(&mut r.controls, r.status, [9, 0x96, 1, 127], 0)
        );
        assert_eq!(r.controls.cues[0].hot(1), None);
        assert!(r.controls.load_usb(0));
        r.controls.decks[0].usb_audio = State::Ready;
        r.status.revisions[0] = r.controls.decks[0].cue;
        r.status.positions[0] = 123_456;
        r.send([9, 0x96, 1, 127]);
        assert_eq!(
            r.surface.edited.take(),
            Some((0, Key::Pad(1), Some(123_456)))
        );
        r.send([9, 0x96, 1, 0]);
        assert!(!r.controls.decks[0].playing);
        r.status.positions[0] = 987_654;
        r.send([9, 0x96, 1, 127]);
        assert_eq!(r.surface.edited, None);
        assert_eq!(r.controls.decks[0].seek, 123_456);
        assert!(r.controls.decks[0].playing);
        assert!(!r.controls.load_usb(0));
        r.status.ticks = 40;
        assert_eq!(r.leds()[0][3], 0);
        r.send([8, 0x86, 1, 48]);
        assert!(!r.controls.decks[0].playing);
        assert_eq!(r.controls.decks[0].seek, 123_456);
        r.send([9, 0x96, 1, 127]);
        r.send([9, 0x91, 7, 127]);
        r.send([9, 0x96, 1, 0]);
        assert!(r.controls.decks[0].playing);
        assert_eq!(r.leds()[0][3], 127);
        r.send([9, 0x96, 1, 127]);
        r.send([9, 0x96, 1, 0]);
        assert!(r.controls.decks[0].playing);
        r.send([9, 0x91, 6, 127]);
        assert_eq!(r.controls.decks[0].seek, 0);
        assert!(r.controls.load_usb(0));
        assert_eq!(r.controls.cues[0].hot(1), None);
    }

    #[test]
    fn shifted_search_spans_nine_seconds_and_stops_at_playable_audio() {
        for (rate48, span) in [(false, 396_900), (true, 432_000)] {
            for (name, quarter) in [
                (b"DJControl Mix Ultra".as_slice(), 62),
                (b"DJControl Mix", 62),
                (b"DDJ-200", 32),
                (b"DDJ-FLX2", 32),
            ] {
                let mapping = Mapping::from_ble_name(name).expect("controller");
                let mut frame = 0;
                for _ in 0..4 {
                    frame = search(mapping, frame, quarter, Some(u32::MAX), rate48);
                }
                assert_eq!(frame, span);
                assert_eq!(search(mapping, 5, -1, None, rate48), 0);
                assert_eq!(search(mapping, 5, 1, Some(24), rate48), 24);
                assert_eq!(search(mapping, 24, 1, Some(24), rate48), 24);
                assert_eq!(search(mapping, 25, 1, Some(24), rate48), 25);
                assert_eq!(search(mapping, 25, 1, None, rate48), 25);
            }
        }
    }

    #[test]
    fn transport_lamps_share_phase_and_follow_play_intent() {
        let mut r = Rig::new();
        for tick in 0..160 {
            r.status.ticks = tick;
            let lamps = r.leds();
            for i in [0, STRIP_LAMPS] {
                assert_eq!(lamps[i][3] != 0, tick % 80 < 40);
                assert_eq!(lamps[i + 1][3] != 0, tick % 40 < 20);
            }
        }
        r.send([9, 0x91, 7, 127]);
        r.send([9, 0x91, 8, 127]);
        assert_eq!([r.leds()[0][3], r.leds()[1][3]], [127, 0]);
        r.send([9, 0x91, 8, 0]);
        r.send([9, 0x91, 7, 127]);
        r.send([9, 0x91, 6, 127]);
        r.send([9, 0x91, 6, 0]);
        r.send([9, 0x91, 6, 127]);
        assert_eq!([r.leds()[0][3], r.leds()[1][3]], [0, 127]);
        r.send([9, 0x91, 7, 127]);
        assert_eq!([r.leds()[0][3], r.leds()[1][3]], [127, 127]);
    }
}
