//! Show the mounted volume and MIDI-ready controller before the first
//! selection. The USB task keeps ownership of the catalog and its cursor.

use super::*;
use crate::{
    radio::LinkState,
    startup::{Midi, Startup},
};

impl Screen {
    pub(super) fn waiting(
        &mut self,
        canvas: &mut Canvas<'_, impl Stored>,
        controls: &Controls,
        status: Status,
    ) -> [Option<Area>; 6] {
        let mut dirty = [None; 6];
        let old = self.previous.replace((*controls, status));
        let help = |link| match link {
            LinkState::Passkey(_)
            | LinkState::PairFailed(_)
            | LinkState::Failed(_)
            | LinkState::Reset => Some(link),
            _ => None,
        };
        let page_changed = self.next.as_ref().is_some_and(|p| {
            self.page
                .as_ref()
                .is_none_or(|old| p.offline != old.offline || p.volume != old.volume)
        });
        // A MIDI host supplies no music. Suspending or resuming it
        // shouldn't change the checklist or trigger an LCD transfer.
        let checklist = |startup| match startup {
            Startup::Computer(Midi::Ready | Midi::Suspended) => Startup::Waiting,
            other => other,
        };
        let changed = page_changed
            || old.is_none_or(|(c, s)| {
                checklist(c.startup) != checklist(controls.startup)
                    || s.peer != status.peer
                    || help(s.link) != help(status.link)
            });
        if let Some(next) = self.next.take() {
            self.page = Some(next);
        }

        if changed {
            let page = self.page.as_ref();
            let mounted = controls.startup.mounted();
            let volume = page
                .filter(|p| mounted && p.offline.is_none() && !p.volume.is_empty())
                .map_or("USB Drive", |p| p.volume.as_str());
            let peer = status.peer.as_ref().map(crate::radio::PeerName::label);
            let ready = matches!(controls.startup, Startup::Ready(_));
            canvas.0.fill(INK.into());
            canvas.wordmark(16);
            canvas.bold(
                120,
                100,
                if ready {
                    "USB+Bluetooth Ready"
                } else {
                    "Waiting for USB+Bluetooth"
                },
                WHITE,
            );

            canvas.check(122, mounted, volume);
            canvas.check(
                151,
                peer.is_some(),
                peer.filter(|s| !s.is_empty())
                    .unwrap_or("Bluetooth Controller"),
            );

            // Keep errors and passkey prompts visible even if the controller
            // cannot pair. They must not obscure the standalone shortcut.
            match help(status.link) {
                Some(_) => {
                    let (line, color) = panel::link_label(status.link);
                    canvas.small(120, 186, &line, color);
                }
                _ if !mounted => {
                    if let Some((title, _)) = page.and_then(|p| p.offline)
                        && title != "Waiting for USB"
                    {
                        canvas.small(120, 186, title, MUTED);
                    }
                }
                _ => {}
            }
            canvas.rect(0, 207, 240, 33, PLATE);
            if controls.startup == Startup::Computer(Midi::Blocked) {
                canvas.bold(120, 217, "Install request blocked", WHITE);
            } else if ready {
                canvas.bold(120, 217, "Let's go!", MINT);
            } else if controls.startup.offers_sel() {
                canvas.bold(120, 217, "SEL to continue without Bluetooth", WHITE);
            } else if !mounted {
                canvas.small(120, 219, "Connect a powered FAT32 drive", MUTED);
            }
            let lamps = canvas.lights(true, INK, &status);
            // The logo never changes on this page. After the first frame
            // send only the checklist and, if necessary, the two dots.
            if let Some((_, prior)) = old.filter(|(c, _)| c.startup.waiting()) {
                dirty[0] = Some(Area::new(0, 96, 240, 144));
                if panel::lights(&prior) != panel::lights(&status) {
                    dirty[1] = Some(lamps);
                }
            } else {
                dirty[0] = Some(Area::new(0, 0, 240, 240));
            }
        } else if old.is_some_and(|(_, prior)| panel::lights(&prior) != panel::lights(&status)) {
            dirty[0] = Some(canvas.lights(true, INK, &status));
        }
        dirty
    }
}

impl<P: Stored> Canvas<'_, P> {
    fn check(&mut self, y: u16, checked: bool, name: &str) {
        let ink = if checked { MINT } else { MUTED };
        self.rect(10, y, 220, 26, PLATE);
        self.rect(17, y + 6, 14, 14, ink);
        if checked {
            // Two short diagonals form a check at the native LCD resolution.
            for n in 0..4 {
                self.rect(19 + n, y + 12 + n, 2, 2, INK);
            }
            for n in 0..7 {
                self.rect(22 + n, y + 15 - n, 2, 2, INK);
            }
        } else {
            self.rect(19, y + 8, 10, 10, PLATE);
        }
        let label = crate::browser::label::<26>(name);
        let center = 39 + 7 * u16::try_from(label.len()).expect("26 cells") / 2;
        self.bold(center, y + 7, &label, if checked { WHITE } else { MUTED });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{browser::View, radio::PeerName};
    use fm1_controls::Button;

    #[test]
    fn a_drive_present_at_boot_waits_for_the_whole_intro() {
        let mut c = Controls::boot();
        let mut screen = Screen::new();
        let mut panel = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut status = Status {
            link: LinkState::Scanning,
            splash: Some(0),
            ..Default::default()
        };
        let page = View {
            volume: "MYMUSIC".try_into().expect("label"),
            ..Default::default()
        };
        c.startup.mount(true);
        screen.set_page(page.clone());
        for key in [0, 100, 349] {
            status.splash = Some(key);
            c.check_startup(400, status.link, status.splash.is_some());
            screen.draw(&mut panel, &c, status);
            assert_eq!(panel[120 * WIDTH], GRID_CENTER);
            assert!(!c.startup.offers_sel());
            c.intro.presented();
        }
        status.splash = None;
        c.check_startup(401, status.link, status.splash.is_some());
        screen.draw(&mut panel, &c, status);
        assert!(c.startup.offers_sel());
        assert_eq!(panel[128 * WIDTH + 17], MINT);
        assert!(panel[217 * WIDTH..].contains(&Rgb565::from(WHITE)));
        screen.set_page(page);
        assert_eq!(screen.draw(&mut panel, &c, status), [None; 6]);
    }

    #[test]
    fn a_midi_host_looks_like_an_empty_drive_port_even_after_a_mount() {
        let mut screen = Screen::new();
        let mut lcd = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut controls = Controls::boot();
        controls.startup = Startup::Running;
        let status = Status {
            peer: Some(PeerName::from_report(b"DJControl Mix Ultra")),
            link: LinkState::Ready(true),
            ..Status::default()
        };
        screen.draw(&mut lcd, &controls, status);
        let decks = lcd;
        controls.startup = Startup::Waiting;
        screen.draw(&mut lcd, &controls, status);
        let waiting = lcd;
        assert_eq!(waiting[128 * WIDTH + 17], MUTED);
        assert_eq!(waiting[157 * WIDTH + 17], MINT);

        screen.set_page(View {
            volume: "OLD DRIVE".try_into().expect("label"),
            ..Default::default()
        });
        controls.startup = Startup::Mounted;
        screen.draw(&mut lcd, &controls, status);
        assert_eq!(lcd[128 * WIDTH + 17], MINT);

        // The old listing may still be cached when the port switches roles.
        controls.startup = Startup::Computer(Midi::Ready);
        screen.draw(&mut lcd, &controls, status);
        assert!(lcd == waiting);
        for state in [Midi::Suspended, Midi::Ready] {
            controls.startup = Startup::Computer(state);
            assert_eq!(screen.draw(&mut lcd, &controls, status), [None; 6]);
            assert!(lcd == waiting);
        }
        controls.startup = Startup::Computer(Midi::Blocked);
        let dirty = screen.draw(&mut lcd, &controls, status);
        assert_eq!(dirty[0], Some(Area::new(0, 96, 240, 144)));
        assert!(lcd[..207 * WIDTH] == waiting[..207 * WIDTH]);
        assert!(lcd[207 * WIDTH..] != waiting[207 * WIDTH..]);
        controls.startup = Startup::Computer(Midi::Ready);
        screen.draw(&mut lcd, &controls, status);
        assert!(lcd == waiting);
        controls.startup = Startup::Running;
        screen.draw(&mut lcd, &controls, status);
        assert!(lcd == decks);
        controls.startup = Startup::Computer(Midi::Ready);
        let dirty = screen.draw(&mut lcd, &controls, status);
        assert_eq!(dirty[0], Some(Area::new(0, 0, 240, 240)));
        assert!(lcd == waiting);
    }

    #[test]
    fn scanning_blinks_in_place_and_ready_shows_the_decks() {
        let mut screen = Screen::new();
        let mut buffer = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut c = Controls::boot();
        let mut status = Status {
            link: LinkState::Scanning,
            ..Default::default()
        };
        let dot = 8 * WIDTH + 222;
        let check = 128 * WIDTH + 17;
        let pending = View::message("Waiting for USB", "Connect a powered FAT32 stick");
        screen.set_page(pending.clone());
        screen.draw(&mut buffer, &c, status);
        assert_eq!(buffer[dot], rgb565(0x389aff));
        assert_eq!(buffer[check], MUTED);
        screen.set_page(pending);
        assert_eq!(screen.draw(&mut buffer, &c, status), [None; 6]);

        status.ticks = 50;
        let dirty = screen.draw(&mut buffer, &c, status);
        assert_eq!(dirty[0], Some(Area::new(219, 5, 18, 7)));
        assert_eq!(buffer[dot], INK);
        c.startup.mount(true);
        c.check_startup(50, status.link, false);
        let page = View {
            volume: "MYMUSIC".try_into().expect("label"),
            ..Default::default()
        };
        screen.set_page(page.clone());
        let mount = screen.draw(&mut buffer, &c, status);
        assert_eq!(mount[0], Some(Area::new(0, 96, 240, 144)));
        assert_eq!(buffer[check], MINT);
        assert_eq!(buffer[check + 29 * WIDTH], MUTED);
        status.link = LinkState::Ready(true);
        status.peer = Some(PeerName::from_report(b"DJControl Mix Ultra"));
        c.check_startup(50, status.link, false);
        screen.draw(&mut buffer, &c, status);
        assert_eq!(buffer[check + 29 * WIDTH], MINT);
        assert_eq!(buffer[dot], rgb565(0x50ed82));
        status.ticks = 150;
        c.check_startup(150, status.link, false);
        screen.draw(&mut buffer, &c, status);
        let mut clean = Screen::new();
        let mut reference = [Rgb565::BLACK; WIDTH * WIDTH];
        clean.set_page(page);
        clean.draw(&mut reference, &c, status);
        assert!(buffer == reference);
        assert_eq!(buffer[dot], rgb565(0x50ed82));
        assert!(!c.browser.open);
        assert_eq!(screen.draw(&mut buffer, &c, status), [None; 6]);
        c.apply(|b| b == Button::Sel, |_| false, |_| 0);
        assert!(c.browser.open);
        screen.draw(&mut buffer, &c, status);
        clean.draw(&mut reference, &c, status);
        assert!(buffer == reference);
    }

    #[test]
    fn standalone_has_no_radio_light_and_xruns_touch_only_the_lamps() {
        let mut c = Controls::boot();
        c.startup.mount(true);
        c.check_startup(0, LinkState::Scanning, false);
        c.apply(|b| b == Button::Sel, |_| false, |_| 0);
        let mut s = Status::default();
        let mut screen = Screen::new();
        let mut buffer = [Rgb565::BLACK; WIDTH * WIDTH];
        screen.set_page(View::default());
        screen.draw(&mut buffer, &c, s);
        assert_eq!(buffer[8 * WIDTH + 222], SELECTED_PLATE);
        s.ticks = 20;
        s.refill(false, None, s.ticks);
        let dirty = screen.draw(&mut buffer, &c, s);
        assert_eq!(
            dirty,
            [None, None, None, None, Some(Area::new(219, 5, 18, 7)), None]
        );
        assert_eq!(buffer[8 * WIDTH + 233], Rgb565::new(31, 40, 0));
        s.ticks = 40;
        s.refill(false, None, s.ticks);
        screen.draw(&mut buffer, &c, s);
        assert_eq!(buffer[8 * WIDTH + 233], Rgb565::new(31, 14, 7));
        s.ticks = 140;
        screen.draw(&mut buffer, &c, s);
        assert_eq!(buffer[8 * WIDTH + 233], SELECTED_PLATE);
    }
}
