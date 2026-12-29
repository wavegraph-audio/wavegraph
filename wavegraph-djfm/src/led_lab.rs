//! Repeatable lamp comparisons using the connected controller's mapping. Only the radio
//! session advances the pattern, so an LCD redraw cannot skip a note.
//! The trial owns the lamps until HOME. No idle repairs mask losses.

use fm1_controls::{
    Encoder,
    buttons::{ButtonGroup, FunctionButtonId as Id, FunctionButtons},
    turn_bounded,
};
use wavegraph_controller::{Deck, LedMethod, Mapping, panel::PadMode, usb_midi};

pub(crate) const METHODS: [&str; 8] = [
    "Grouped 127",
    "Alternate 127",
    "Note Off 0",
    "Note Off 64",
    "On first",
    "Velocity 1",
    "Velocity 126",
    "Mapped",
];
pub(crate) const WRITES: [&str; 3] = ["Changes", "All pads", "Repeat"];
const GAP: [u8; 4] = [0, 1, 2, 4];
const HOLD: [u8; 4] = [0, 25, 50, 100];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Lab {
    mapping: Option<&'static Mapping>,
    pub open: bool,
    pub fast: bool,
    pub fx: bool,
    pub method: u8,
    pub writes: u8,
    gap: u8,
    hold: u8,
    advance: u8,
    reset: u8,
}

impl Lab {
    pub const fn new() -> Self {
        Self {
            mapping: None,
            open: false,
            fast: false,
            fx: true,
            method: 0,
            writes: 0,
            gap: 0,
            hold: 2,
            advance: 0,
            reset: 0,
        }
    }

    fn bank(self) -> PadMode {
        if self.fx {
            PadMode::Fx
        } else {
            PadMode::HotCue
        }
    }

    fn supported(self) -> bool {
        let Some(map) = self.mapping else {
            return false;
        };
        [Deck::A, Deck::B]
            .into_iter()
            .all(|deck| (0..4).all(|slot| map.pad_lamp(deck, self.bank(), slot).is_some()))
    }

    pub fn connected_to(self, mapping: &Mapping) -> bool {
        self.mapping == Some(mapping)
    }

    // Load the physical controller's defaults only when its mapping
    // changes. Reopening the lab must preserve the last comparison.
    #[cfg(any(target_os = "none", test))]
    pub fn connect(&mut self, mapping: &'static Mapping) {
        if self.connected_to(mapping) {
            return;
        }
        let profile = mapping.pad_leds();
        *self = Self {
            mapping: Some(mapping),
            open: self.open,
            fast: profile.changed_first,
            method: profile.method as u8,
            writes: profile.writes as u8,
            gap: match profile.gap_ms {
                10 => 1,
                20 => 2,
                40 => 3,
                _ => 0,
            },
            hold: match profile.dwell_ms {
                0 => 0,
                250 => 1,
                1000 => 3,
                _ => 2,
            },
            ..Self::new()
        };
        if !self.supported() {
            self.fx = false;
        }
    }

    pub fn register(self, buttons: &mut FunctionButtons) -> bool {
        if !buttons[Id::Save].available() {
            buttons.register(Id::Save).dim();
        }
        if self.open {
            for id in [Id::Fx, Id::Sel, Id::Glo, Id::Rec] {
                buttons.register(id);
            }
        }
        self.open
    }

    pub fn route(&mut self, buttons: &FunctionButtons, turn: impl Fn(Encoder) -> i8) -> bool {
        if buttons[Id::Save].pressed() {
            self.open = !self.open;
            return true;
        }
        if !self.open {
            return false;
        }
        if buttons[Id::Home].pressed() {
            self.open = false;
            return true;
        }
        self.fast ^= buttons[Id::Glo].pressed();
        if buttons[Id::Fx].pressed() {
            self.fx = !self.fx;
            if !self.supported() {
                self.fx = !self.fx;
            }
        }
        self.method = turn_bounded(self.method, turn(Encoder::Knob1), 1, 0..=7);
        self.gap = turn_bounded(self.gap, turn(Encoder::Knob2), 1, 0..=3);
        self.writes = turn_bounded(self.writes, turn(Encoder::Knob3), 1, 0..=2);
        self.hold = turn_bounded(self.hold, turn(Encoder::Knob4), 1, 0..=3);
        if buttons[Id::Sel].pressed() {
            self.advance = self.advance.wrapping_add(1);
        }
        if buttons[Id::Rec].pressed() {
            self.reset = self.reset.wrapping_add(1);
        }
        true
    }

    pub fn gap(self) -> u8 {
        GAP[usize::from(self.gap)]
    }

    pub fn hold(self) -> u8 {
        HOLD[usize::from(self.hold)]
    }

    /// For a change, send old and new on each deck. Grouping leaves
    /// identical adjacent statuses eligible for running status. Alternating
    /// A/B forces an explicit status even if the BSP batches all four.
    fn event(self, pad: u8, cursor: u8, full: bool) -> [u8; 4] {
        let mask = if full { 3 } else { 1 };
        let method = LedMethod::ALL[usize::from(self.method)];
        let (deck, column) = if method == LedMethod::Alternate127 {
            (cursor & 1, cursor >> 1)
        } else {
            (u8::from(cursor > mask), cursor & mask)
        };
        let slot = if full && method == LedMethod::OnFirst {
            pad.wrapping_add(column) & 3
        } else if full {
            column
        } else if (column == 0) == (method == LedMethod::OnFirst) {
            pad
        } else {
            pad.wrapping_sub(1) & 3
        };
        let deck = if deck == 0 { Deck::A } else { Deck::B };
        let mut lamp = self
            .mapping
            .expect("trial requires a connected controller")
            .pad_lamp(deck, self.bank(), slot)
            .expect("trial requires four mapped lamps per deck");
        if slot != pad {
            lamp[2] = 0;
        }
        usb_midi::encode(0, method.encode(lamp)).expect("validated pad binding")
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Report {
    pub active: bool,
    pub pad: u8,
    pub step: u16,
    pub queued: u16,
    pub busy: u16,
}

impl Report {
    pub const IDLE: Self = Self {
        active: false,
        pad: 0,
        step: 0,
        queued: 0,
        busy: 0,
    };
}

#[derive(Default)]
pub(crate) struct Trial {
    pub report: Report,
    settings: Option<Lab>,
    cursor: u8,
    full: bool,
    repeat: bool,
    last: u32,
}

impl Trial {
    /// Dwell time starts on acceptance of the last event. Never replay
    /// missed steps in a burst after queue pressure or a radio stall.
    pub fn poll(&mut self, lab: Lab, now: u32, mut send: impl FnMut([u8; 4]) -> bool) -> u32 {
        if !lab.supported() {
            *self = Self::default();
            return 0;
        }
        let mut elapsed = now.wrapping_sub(self.last);
        let wait = u32::from(lab.gap());
        // A manual step changes only the sequence. A new method or reset
        // starts from a complete eight-lamp baseline with fresh counters.
        if self.settings.is_none_or(|old| {
            Lab {
                advance: lab.advance,
                fast: lab.fast,
                ..old
            } != lab
        }) {
            *self = Self {
                full: true,
                report: Report {
                    active: true,
                    ..Report::default()
                },
                ..Self::default()
            };
            elapsed = wait;
        } else if self.cursor == 8 {
            if self.repeat {
                if elapsed < wait.max(4) {
                    return 0;
                }
                self.repeat = false;
            } else {
                let manual = self.settings.is_some_and(|old| old.advance != lab.advance);
                if !manual && (lab.hold() == 0 || elapsed < u32::from(lab.hold())) {
                    return 0;
                }
                self.report.pad = self.report.pad.wrapping_add(1) & 3;
                self.report.step = self.report.step.wrapping_add(1);
                self.full = lab.writes == 1;
                self.repeat = lab.writes == 2;
                self.settings = Some(lab);
            }
            self.cursor = 0;
        }
        self.settings.get_or_insert(lab);
        if elapsed < wait {
            return 0;
        }
        let mut sent = 0_u32;
        let budget = if wait == 0 { 4 } else { 1 };
        for _ in 0..budget {
            if !send(lab.event(self.report.pad, self.cursor, self.full)) {
                self.report.busy = self.report.busy.saturating_add(1);
                break;
            }
            self.last = now;
            self.report.queued = self.report.queued.saturating_add(1);
            sent = sent.saturating_add(1);
            self.cursor = self.cursor.saturating_add(1);
            if self.cursor == if self.full { 8 } else { 4 } {
                self.cursor = 8;
                break;
            }
        }
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Status,
        controls::Controls,
        radio::{LinkState, Peer},
        session::Session,
    };
    use fm1_bluetooth::midi::{Encode, Encoder as MidiEncoder};
    use fm1_controls::Button;

    fn mix_ultra() -> Lab {
        Lab {
            mapping: Some(Peer::mix_ultra().mapping),
            ..Lab::new()
        }
    }

    #[test]
    fn trials_wait_for_the_connected_mapping() {
        let mut trial = Trial::default();
        assert_eq!(trial.poll(Lab::new(), 0, |_| true), 0);
        assert!(!trial.report.active);

        let mut c = Controls::new();
        let mut session = Session::mix_ultra();
        c.lab.open = true;
        session.tick(&mut c, 1);
        let other = Peer::from_report(b"DDJ-200").expect("DDJ-200");
        assert!(session.transition(LinkState::Ready(true), other, 2));
        let mut sent = false;
        session.feedback(&c, Status::default(), 2, |_| {
            sent = true;
            true
        });
        assert!(!sent);
        session.tick(&mut c, 3);
        session.feedback(&c, Status::default(), 3, |[_, channel, ..]| {
            assert!(matches!(channel, 0x97 | 0x99));
            true
        });
        let mut status = Status::default();
        session.publish(&mut status);
        assert!(status.lab.active);
        assert!(status.lab.queued > 0);
    }

    #[test]
    fn four_changes_really_have_distinct_wire_encodings() {
        let bytes = |method| {
            let lab = Lab {
                method,
                ..mix_ultra()
            };
            let mut encoder = MidiEncoder::new();
            let mut buffer = [0; 20];
            let mut packet = encoder.begin(&mut buffer);
            for cursor in 0..4 {
                assert_eq!(packet.add(lab.event(1, cursor, false), 0), Encode::Added);
            }
            packet.as_bytes().to_vec()
        };
        assert_eq!(
            bytes(0),
            [
                128, 128, 0x96, 32, 0, 128, 33, 127, 128, 0x97, 32, 0, 128, 33, 127,
            ]
        );
        assert_eq!(
            bytes(1),
            [
                128, 128, 0x96, 32, 0, 128, 0x97, 32, 0, 128, 0x96, 33, 127, 128, 0x97, 33, 127,
            ]
        );
        assert_eq!(bytes(2)[2..5], [0x86, 32, 0]);
        assert_eq!(bytes(3)[2..5], [0x86, 32, 64]);
        assert_eq!(bytes(4)[2..5], [0x96, 33, 127]);
        let on_first = Lab {
            method: 4,
            ..mix_ultra()
        };
        assert_eq!(on_first.event(3, 0, true), [9, 0x96, 35, 127]);
        assert_eq!(on_first.event(3, 4, true), [9, 0x97, 35, 127]);
        assert_eq!(bytes(5)[7], 1);
        assert_eq!(bytes(6)[7], 126);
    }

    #[test]
    fn every_recipe_moves_one_light_per_deck_through_wrap() {
        for method in 0..=7 {
            for fx in [false, true] {
                for writes in 0..=2 {
                    let mut lab = Lab {
                        method,
                        fx,
                        writes,
                        hold: 0,
                        ..mix_ultra()
                    };
                    let mut trial = Trial::default();
                    let mut physical = [[true; 4]; 2];
                    let mut now = u32::MAX - 2;
                    for step in 0..=4 {
                        lab.advance = step;
                        for _ in 0..10 {
                            trial.poll(lab, now, |event| {
                                let (cable, [status, note, v]) =
                                    usb_midi::decode(event).expect("valid note");
                                assert_eq!(cable, 0);
                                assert_eq!(note & !3, if fx { 32 } else { 0 });
                                assert!(matches!(status, 0x86 | 0x87 | 0x96 | 0x97));
                                physical[usize::from(status & 1)][usize::from(note & 3)] =
                                    status >= 0x90 && v != 0;
                                true
                            });
                            now = now.wrapping_add(1);
                        }
                        let expected = core::array::from_fn(|i| i == usize::from(step & 3));
                        assert_eq!(physical, [expected; 2]);
                        assert_eq!(trial.report.step, u16::from(step));
                    }
                    assert_eq!(trial.report.queued, if writes == 0 { 24 } else { 40 });
                }
            }
        }
    }

    #[test]
    fn pressure_retries_the_exact_event_and_dwell_starts_after_the_final_write() {
        let mut trial = Trial::default();
        let lab = Lab {
            gap: 2,
            ..mix_ultra()
        };
        let mut first = None;
        assert_eq!(
            trial.poll(lab, 0, |p| {
                first = Some(p);
                false
            }),
            0
        );
        assert_eq!(trial.report.busy, 1);
        assert_eq!(trial.poll(lab, 100, |p| Some(p) == first), 1);
        for t in 101_u32..=114 {
            assert_eq!(trial.poll(lab, t, |_| true), u32::from(t.is_multiple_of(2)));
        }
        assert_eq!(trial.poll(lab, 163, |_| true), 0);
        assert_eq!(trial.poll(lab, 164, |_| true), 1);
        assert_eq!(trial.report.pad, 1);
    }

    #[test]
    fn save_is_available_without_usb_and_home_restores_the_live_lamps() {
        let mut c = Controls::boot();
        let mut session = Session::default();
        let mut status = Status::default();
        let ultra = Peer::from_report(b"DJControl Mix Ultra").expect("Mix Ultra");
        session.transition(LinkState::Ready(true), ultra, 0);
        let press = |c: &mut Controls, button| c.apply(|b| b == button, |_| false, |_| 0);
        assert!(c.buttons()[Id::Save].available());
        press(&mut c, Button::Save);
        assert!(c.lab.open && c.buttons()[Id::Rec].available());
        c.decks[0].hold = true;
        session.tick(&mut c, 1);
        assert!(!c.decks[0].hold);
        session.feedback(&c, status, 1, |_| true);
        session.publish(&mut status);
        assert!(status.lab.active);
        assert_eq!(status.lab.queued, 4);
        let before = c;
        session.receive(&mut c, status, [9, 0x96, 0x22, 127], 2);
        assert_eq!(before, c);
        session.gap(&mut c);
        session.feedback(&c, status, 3, |_| true);
        session.publish(&mut status);
        assert_eq!(status.lab.queued, 4);
        press(&mut c, Button::Home);
        assert!(!c.lab.open);
        // Empty decks have steady lamps. HOME must restore the entire
        // live mapping, including the FX selectors, four writes per poll.
        let buttons = session.surface.buttons(&c, &status);
        let frame = ultra.mapping.feedback(&buttons, 4);
        let expected = frame.messages();
        let mut paint = Vec::new();
        for t in (4..).step_by(2).take(expected.len().div_ceil(4)) {
            session.feedback(&c, status, t, |p| {
                let (cable, message) = usb_midi::decode(p).expect("valid lamp packet");
                assert_eq!(cable, 0);
                paint.push(message);
                true
            });
        }
        assert_eq!(paint.len(), expected.len());
        assert!(expected.iter().all(|message| paint.contains(message)));
        session.publish(&mut status);
        assert!(!status.lab.active);
        session.transition(LinkState::Off, ultra, 20);
        session.transition(
            LinkState::Ready(true),
            Peer::from_report(b"DJControl Mix").expect("original Mix"),
            22,
        );
        press(&mut c, Button::Save);
        session.tick(&mut c, 24);
        let before = c;
        session.receive(&mut c, status, [9, 0x91, 7, 127], 24);
        assert_eq!(before, c);
        let mut probes = 0_u8;
        session.feedback(&c, status, 24, |[_, channel, note, velocity]| {
            assert!(matches!(channel, 0x96 | 0x97));
            assert!(note < 4);
            assert_eq!(velocity, if note == 0 { 126 } else { 0 });
            probes = probes.saturating_add(1);
            true
        });
        assert_eq!(probes, 4);
        session.publish(&mut status);
        assert!(status.lab.active);
        assert!(!c.lab.fx);
    }

    #[test]
    fn trial_follows_the_active_profile_including_nonconsecutive_channels() {
        let mut lab = Lab::new();
        lab.connect(Mapping::from_ble_name(b"DJControl Mix Ultra").expect("Ultra"));
        assert_eq!(METHODS[usize::from(lab.method)], "Alternate 127");
        assert_eq!((lab.gap(), lab.writes, lab.hold()), (0, 0, 50));
        for name in [b"DDJ-200".as_slice(), b"DDJ-FLX2"] {
            lab.connect(Mapping::from_ble_name(name).expect("controller"));
            assert!(!lab.fx);
            assert_eq!(lab.event(0, 0, true), [9, 0x97, 0, 127]);
            assert_eq!(lab.event(0, 4, true), [9, 0x99, 0, 127]);
        }
    }
}
