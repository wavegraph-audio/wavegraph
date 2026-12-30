//! Show the empty decks once both sources have become usable.
//! A mount owns the drive name, the MIDI session owns the peer name,
//! and neither can arm an automatic transition on a subsequent reconnect.

use crate::{controls::Controls, radio::LinkState};
use fm1::time::Timers;

/// CPU0 arms the scratch only once the first complete image is on the LCD.
/// USB and Bluetooth may finish in either order while the display warms up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Intro {
    Pending,
    Visible,
    Skip,
}

impl Intro {
    /// HOME may have dismissed the splash during the last DMA transfer.
    pub fn presented(&mut self) {
        if *self == Self::Pending {
            *self = Self::Visible;
        }
    }
}

/// A configured computer owns USB0 until physical unplug or a failed reset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(
    not(any(test, target_os = "none")),
    allow(dead_code, reason = "The desktop preview has no USB0 port.")
)]
pub(crate) enum Midi {
    Ready,
    Suspended,
    Blocked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Startup {
    #[cfg_attr(
        not(any(test, target_os = "none")),
        allow(dead_code, reason = "Only a connected USB host can enter this page.")
    )]
    Computer(Midi),
    Waiting,
    /// The first listing succeeded. Wait for a radio poll after the intro.
    Mounted,
    /// First visible tick of the panel-only shortcut.
    UsbOnly(u32),
    /// Both checkboxes have been visible since this 100 Hz tick.
    Ready(u32),
    Running,
    Standalone,
}

impl Startup {
    pub fn waiting(self) -> bool {
        !matches!(self, Self::Running | Self::Standalone)
    }

    pub fn mounted(self) -> bool {
        matches!(self, Self::Mounted | Self::UsbOnly(_) | Self::Ready(_))
    }

    pub fn offers_sel(self) -> bool {
        matches!(self, Self::UsbOnly(_))
    }

    /// Begin SEL at full brightness even if USB mounts at a trough of
    /// the free-running clock. Slow pulses last 256 ticks and peak at
    /// half a turn. No other label animates on this page.
    pub fn lamp_tick(self, now: u32) -> u32 {
        match self {
            Self::UsbOnly(start) => now.wrapping_sub(start).wrapping_add(128),
            _ => now,
        }
    }

    pub fn mount(&mut self, present: bool) {
        if self.waiting() {
            *self = if present {
                Self::Mounted
            } else {
                Self::Waiting
            };
        }
    }
}

impl Controls {
    /// The USB image starts with two empty decks, including in the simulator.
    pub fn boot() -> Self {
        let mut c = Self::new();
        c.intro = Intro::Pending;
        for deck in &mut c.decks {
            deck.usb = true;
        }
        c.startup = Startup::Waiting;
        c
    }

    /// Count a second from readiness after the intro. A failed connection,
    /// lost mount or renewed scan cancels the deadline, even across tick wrap.
    pub fn check_startup(&mut self, now: u32, link: LinkState, splash: bool) {
        if !splash {
            self.intro = Intro::Skip;
        }
        if !self.startup.mounted() {
            return;
        }
        self.startup = match self.startup {
            _ if splash => Startup::Mounted,
            _ if !matches!(link, LinkState::Ready(_)) => match self.startup {
                prompt @ Startup::UsbOnly(_) => prompt,
                _ => Startup::UsbOnly(now),
            },
            Startup::Ready(since) if now.wrapping_sub(since) >= Timers::TICK_HZ => Startup::Running,
            ready @ Startup::Ready(_) => ready,
            _ => Startup::Ready(now),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Status, controller::Surface, controls::PanelLights};
    use fm1_controls::{
        Button, Encoder, Scan,
        buttons::{Animation, FunctionButtonId as Id, Rate},
    };
    use wavegraph_fm1_core::lamps::DimPwm;

    fn press(c: &mut Controls, button: Button) {
        c.apply(
            |b| b == button,
            |s| s == button.into(),
            |e| i8::from(e == Encoder::Select),
        );
    }

    #[test]
    fn a_computer_can_skip_the_intro_but_never_open_a_stale_drive() {
        let mut c = Controls::boot();
        for state in [Midi::Ready, Midi::Suspended, Midi::Ready, Midi::Blocked] {
            c.startup = Startup::Computer(state);
            press(&mut c, Button::Home);
            press(&mut c, Button::Sel);
            c.check_startup(300, LinkState::Ready(true), false);
            assert_eq!(c.intro, Intro::Skip);
            assert_eq!(c.startup, Startup::Computer(state));
            assert!(!c.browser.open);
            assert!(!c.startup.offers_sel());
        }
    }

    #[test]
    fn empty_decks_invite_selection_until_the_first_assignment() {
        let mut c = Controls::boot();
        c.startup.mount(true);
        c.check_startup(0, LinkState::Scanning, false);
        press(&mut c, Button::Sel);
        let mut lights = PanelLights::default();
        for (edge, open) in [(Button::Sel, true), (Button::Home, false)] {
            press(&mut c, edge);
            assert_eq!(c.browser.open, open);
            let animation = if open {
                Animation::Steady
            } else {
                Animation::Pulse(Rate::Slow)
            };
            assert_eq!(c.buttons()[Id::Sel].animation(), Some(animation));
            for tick in 0..256 {
                let leds = c.leds(&mut lights, tick);
                assert!(!leds.is_on(Button::Seq));
                for button in [Button::Env, Button::Glo, Button::Fx] {
                    assert!(leds.is_on(button), "{button:?} dark at tick {tick}");
                }
            }
        }
        for deck in 0..2 {
            assert!(c.load_usb(deck));
            assert_eq!(c.buttons()[Id::Sel].animation(), Some(Animation::Steady));
            c.clear_usb();
        }
    }

    #[test]
    fn beat_fx_bypass_dims_sel_without_disabling_it() {
        let mut c = Controls::new();
        press(&mut c, Button::Fx);
        assert_eq!(c.buttons()[Id::Sel].animation(), Some(Animation::Dim));

        // Hold the display tick still. Each panel sweep should advance
        // the driver's dim clock once, even between display updates.
        let mut lights = PanelLights::default();
        let mut dim = DimPwm::default();
        for _ in 0..12 {
            assert_eq!(c.leds(&mut lights, 0).is_on(Button::Sel), dim.sample());
        }

        press(&mut c, Button::Sel);
        assert!(c.edited_fx().enabled);
        assert_eq!(c.buttons()[Id::Sel].animation(), Some(Animation::Steady));
        for _ in 0..12 {
            assert!(c.leds(&mut lights, 0).is_on(Button::Sel));
        }
    }

    #[test]
    fn setup_pulses_sel_only_while_offering_standalone_mode() {
        let mut c = Controls::boot();
        let mut lights = PanelLights::default();
        let duty = |c: &Controls, lights: &mut PanelLights, tick| {
            // Hold one point of the envelope for 128 complete sweeps
            // to measure its duty independently of the LCD refresh.
            (0..128)
                .filter(|_| c.leds(lights, tick).is_on(Button::Sel))
                .count()
        };
        assert_eq!(duty(&c, &mut lights, 128), 0);
        c.startup.mount(true);
        c.check_startup(1, LinkState::Scanning, true);
        assert_eq!(duty(&c, &mut lights, 128), 0);
        c.check_startup(2, LinkState::Scanning, false);
        assert_eq!(
            c.buttons()[Id::Sel].animation(),
            Some(Animation::Pulse(Rate::Slow))
        );
        assert_eq!(duty(&c, &mut lights, 2), 128);
        c.check_startup(130, LinkState::Connecting, false);
        assert_eq!(duty(&c, &mut lights, 130), 8);
        assert_eq!(duty(&c, &mut lights, 258), 128);

        c.check_startup(300, LinkState::Ready(true), false);
        assert_eq!(duty(&c, &mut lights, 384), 0);
        c.check_startup(350, LinkState::Connecting, false);
        assert_eq!(duty(&c, &mut lights, 350), 128);
        c.clear_usb();
        assert_eq!(duty(&c, &mut lights, 640), 0);
    }

    #[test]
    fn a_held_sel_neither_skips_pairing_on_mount_nor_loads_the_first_row() {
        let mut router = crate::controls::PanelRouter::new();
        let mut c = Controls::boot();
        let sel = [Button::Sel.into()];
        c.scan(&mut router, &Scan::from_switches(&[], &sel));
        c.startup.mount(true);
        c.check_startup(1, LinkState::Scanning, false);
        c.scan(&mut router, &Scan::from_switches(&sel, &sel));
        assert!(!c.browser.open);
        c.scan(&mut router, &Scan::from_switches(&sel, &[]));

        // Even the dark part of a pulse is an active binding.
        let mut lights = PanelLights::default();
        assert!(!c.leds(&mut lights, 129).is_on(Button::Sel));
        c.scan(&mut router, &Scan::from_switches(&[], &sel));
        c.scan(&mut router, &Scan::from_switches(&sel, &sel));
        assert_eq!(c.startup, Startup::Standalone);
        assert_eq!(
            c.buttons()[Id::Sel].animation(),
            Some(Animation::Pulse(Rate::Slow))
        );
        assert!(c.buttons()[Id::Sel].available());
        assert!(c.buttons()[Id::Env].is_on());
        assert!(!c.browser.open);
        assert_eq!(c.browser.pop(), None);

        // Only a new edge on the decks may open the picker. Holding that
        // second press must not activate the first row.
        c.scan(&mut router, &Scan::from_switches(&sel, &[]));
        c.scan(&mut router, &Scan::from_switches(&[], &sel));
        c.scan(&mut router, &Scan::from_switches(&sel, &sel));
        assert!(c.browser.open);
        assert_eq!(c.browser.pop(), None);
    }

    #[test]
    fn select_requires_a_readable_drive_and_cannot_activate_a_hidden_row() {
        let mut c = Controls::boot();
        press(&mut c, Button::Sel);
        assert!(c.startup.waiting());
        assert!(!c.browser.open);
        c.startup.mount(true);
        c.check_startup(100, LinkState::Scanning, false);
        press(&mut c, Button::Sel);
        assert_eq!(c.startup, Startup::Standalone);
        assert!(!c.browser.open);
        assert_eq!(c.browser.pop(), None);
        assert_eq!(c.focus, 0);
        assert!(!c.edited_fx().enabled);
        press(&mut c, Button::Home);
        c.clear_usb();
        c.startup.mount(true);
        c.check_startup(400, LinkState::Scanning, false);
        assert_eq!(c.startup, Startup::Standalone);
        assert!(!c.browser.open);
    }

    #[test]
    fn both_devices_must_stay_ready_for_one_visible_second() {
        let mut c = Controls::boot();
        let ready = LinkState::Ready(true);
        c.check_startup(1, ready, false);
        c.startup.mount(true);
        c.check_startup(200, ready, true);
        c.check_startup(400, ready, false);
        assert!(!c.browser.open);
        c.check_startup(450, LinkState::Connecting, false);
        c.check_startup(540, ready, false);
        c.clear_usb();
        c.check_startup(650, ready, false);
        assert!(!c.browser.open);
        c.startup.mount(true);
        c.check_startup(u32::MAX - 49, ready, false);
        press(&mut c, Button::Sel);
        let mut surface = Surface::mix_ultra();
        for packet in [[9, 0x90, 0, 127], [11, 0xb0, 1, 1], [9, 0x91, 13, 127]] {
            assert!(surface.apply(&mut c, Status::default(), packet, 1));
        }
        c.check_startup(49, ready, false);
        assert!(c.startup.waiting());
        assert!(!c.browser.open);
        c.check_startup(50, ready, false);
        assert_eq!(c.startup, Startup::Running);
        assert_eq!(
            c.buttons()[Id::Sel].animation(),
            Some(Animation::Pulse(Rate::Slow))
        );
        assert!(!c.browser.open);
        assert_eq!(c.browser.pop(), None);
        press(&mut c, Button::Sel);
        assert!(c.browser.open);
        assert_eq!(c.browser.pop(), None);
        press(&mut c, Button::Home);
        c.check_startup(80, LinkState::Scanning, false);
        c.check_startup(200, ready, false);
        c.check_startup(400, ready, false);
        assert!(!c.browser.open);
    }

    #[test]
    fn home_still_returns_to_decks_and_keeps_the_radio_active() {
        let mut c = Controls::boot();
        assert!(!c.buttons()[Id::Env].available());
        assert!(!c.buttons()[Id::Arp].available());
        press(&mut c, Button::Env);
        assert_eq!(c.retry, 0);
        c.pairing_failed = true;
        assert!(c.buttons()[Id::Arp].available());
        press(&mut c, Button::Arp);
        assert_eq!(c.retry, 1);
        assert!(!c.buttons()[Id::Arp].available());
        press(&mut c, Button::Home);
        assert_eq!(c.startup, Startup::Running);
        assert!(c.buttons()[Id::Env].is_on());
        assert!(!c.browser.open);
    }

    #[test]
    fn repeated_radio_polls_preserve_the_full_sel_fade_across_clock_wrap() {
        let mut router = crate::controls::PanelRouter::new();
        let mut c = Controls::boot();
        c.startup.mount(true);
        let mut lights = PanelLights::default();
        let mut lit = [0_u16; 8];
        // Eleven 100 us columns form a sweep. Poll and render on that
        // cadence, crossing tick zero during the first half of the fade.
        // Each eighth of a 2.56 s pulse spans 320,000 us.
        for us in (0..2_560_000_u32).step_by(1_100) {
            let now = (u32::MAX - 63).wrapping_add(us / 10_000);
            c.check_startup(now, LinkState::Scanning, false);
            c.scan(&mut router, &Scan::default());
            let leds = c.leds(&mut lights, now);
            assert!(leds.is_on(Button::Home));
            assert!(!leds.is_on(Button::OctaveDown));
            assert!(!leds.is_on(Button::OctaveUp));
            assert!(!leds.is_on(Button::Fx));
            let count = &mut lit[usize::try_from(us / 320_000).expect("eight intervals")];
            *count = count.saturating_add(u16::from(leds.is_on(Button::Sel)));
        }
        assert!(lit[..4].windows(2).all(|w| w[0] > w[1]), "{lit:?}");
        assert!(lit[4..].windows(2).all(|w| w[0] < w[1]), "{lit:?}");
        assert!(lit.iter().all(|&count| count > 0));
    }
}
