//! Transient connection feedback. Keep the modal appearance local to the
//! LCD so no notification consumes a transport or platter gesture.
use super::*;
use crate::radio::PeerName;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Notice {
    Connected(PeerName),
    Lost(PeerName),
    #[cfg(feature = "browser")]
    Mounted,
    #[cfg(feature = "browser")]
    Rejected(usize, crate::stream::State),
}

#[derive(Debug)]
pub(super) struct Dialogs {
    peer: Option<PeerName>,
    current: Option<(u32, Notice)>,
    #[cfg(feature = "browser")]
    mounted: bool,
    #[cfg(feature = "browser")]
    announce_drive: bool,
    #[cfg(feature = "browser")]
    home: u8,
    #[cfg(feature = "browser")]
    shown: [Option<u8>; 2],
}

impl Dialogs {
    pub(super) const fn new() -> Self {
        Self {
            peer: None,
            current: None,
            #[cfg(feature = "browser")]
            mounted: false,
            #[cfg(feature = "browser")]
            announce_drive: false,
            #[cfg(feature = "browser")]
            home: 0,
            #[cfg(feature = "browser")]
            shown: [None; 2],
        }
    }

    pub(super) fn update(
        &mut self,
        status: Status,
        #[cfg(feature = "browser")] controls: &Controls,
        #[cfg(feature = "browser")] page: Option<&crate::browser::View>,
    ) -> bool {
        let before = self.current;
        let now = status.ticks;
        let duration = 2 * fm1::time::Timers::TICK_HZ;
        if self
            .current
            .is_some_and(|(at, _)| now.wrapping_sub(at) >= duration)
        {
            self.current = None;
        }

        #[cfg(feature = "browser")]
        if let Some(page) = page {
            let mounted = page.offline.is_none();
            if !mounted {
                self.announce_drive = false;
                if matches!(self.current, Some((_, Notice::Mounted))) {
                    self.current = None;
                }
            } else if !self.mounted {
                self.announce_drive = true;
            }
            self.mounted = mounted;
        }

        // A failed connection attempt never had a MIDI-ready peer. Only
        // an actual loss names the last connected device. Reconnect always
        // supersedes a stale disconnect, including a rapid reconnect.
        if self.peer != status.peer {
            if let Some(peer) = status.peer {
                self.current = Some((now, Notice::Connected(peer)));
            } else if let Some(peer) = self.peer {
                self.current = Some((now, Notice::Lost(peer)));
            }
            self.peer = status.peer;
        }

        #[cfg(feature = "browser")]
        {
            // Decoder results arrive after the title. Remember the cue
            // even after the dialog expires, and leave a second failure
            // pending until the first has had its two seconds.
            let input = &controls.browser;
            if let Some((_, Notice::Rejected(i, state))) = self.current {
                let d = controls.decks[i];
                if d.usb_audio != state || self.shown[i] != Some(d.cue) {
                    self.current = None;
                }
            }
            for (i, deck) in controls.decks.iter().enumerate() {
                if deck.usb_audio.issue().is_none() {
                    self.shown[i] = None;
                } else if self.home != input.home {
                    self.shown[i] = Some(deck.cue);
                } else if self.shown[i] != Some(deck.cue)
                    && matches!(self.current, None | Some((_, Notice::Mounted)))
                {
                    self.shown[i] = Some(deck.cue);
                    self.current = Some((now, Notice::Rejected(i, deck.usb_audio)));
                }
            }

            // If both arrive in the same frame, show the drive next.
            if self.current.is_none() && self.announce_drive {
                self.current = Some((now, Notice::Mounted));
                self.announce_drive = false;
            }
            if self.home != input.home {
                self.home = input.home;
                self.current = None;
                self.announce_drive = false;
            }
        }
        before != self.current
    }

    /// On a transition the caller rebuilds the underlying frame once.
    /// During animation repaint over intersecting dirty rectangles before
    /// SPI reads them, leaving the other retained pixels untouched.
    pub(super) fn paint(&self, canvas: &mut Canvas<'_>, dirty: &[Option<Area>]) {
        let Some((_, notice)) = &self.current else {
            return;
        };
        if !dirty.iter().flatten().any(|a| a.y < 157 && a.y + a.h > 83) {
            return;
        }
        let (kind, title, detail, accent) = match notice {
            Notice::Connected(peer) => ("BLUETOOTH MIDI", "Connected!", peer.label(), MINT),
            Notice::Lost(peer) => ("BLUETOOTH MIDI", "Connection lost", peer.label(), APRICOT),
            #[cfg(feature = "browser")]
            Notice::Rejected(i, state) => {
                let Some((_, title, detail)) = state.problem() else {
                    return;
                };
                (["DECK A", "DECK B"][*i], title, detail, APRICOT)
            }
            #[cfg(feature = "browser")]
            Notice::Mounted => (
                "USB STORAGE",
                "Drive ready",
                "FAT32 filesystem readable",
                MINT,
            ),
        };
        canvas.rect(14, 83, 212, 74, Rgb565::BLACK);
        canvas.rect(16, 85, 208, 70, accent);
        canvas.rect(17, 86, 206, 68, INK);
        canvas.rect(17, 86, 206, 18, PLATE);
        canvas.small(120, 90, kind, accent);
        canvas.bold(120, 111, title, WHITE);
        canvas.small(120, 133, detail, accent);
    }
}

#[cfg(all(test, feature = "browser"))]
mod tests {
    use super::*;
    use crate::browser::View;

    #[test]
    fn load_errors_expire_once_per_deck_and_cue() {
        use crate::stream::{Format, State};

        let mut dialogs = Dialogs::new();
        let mut status = Status::default();
        let mut controls = Controls::new();
        let failure = State::Unsupported(Format::FlacRate);
        for i in 0..2 {
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = failure;
        }
        assert!(dialogs.update(status, &controls, None));
        assert_eq!(dialogs.current, Some((0, Notice::Rejected(0, failure))));
        status.ticks = 200;
        assert!(dialogs.update(status, &controls, None));
        assert_eq!(dialogs.current, Some((200, Notice::Rejected(1, failure))));
        status.ticks = 400;
        assert!(dialogs.update(status, &controls, None));
        assert_eq!(dialogs.current, None);
        assert!(!dialogs.update(status, &controls, None));
        assert!(controls.load_usb(0));
        controls.decks[0].usb_audio = failure;
        assert!(dialogs.update(status, &controls, None));
        controls.browser.home = 1;
        assert!(dialogs.update(status, &controls, None));
        assert_eq!(dialogs.current, None);
        assert!(!dialogs.update(status, &controls, None));
    }

    #[test]
    fn simultaneous_connections_queue_once_and_a_failed_probe_never_announces() {
        let mut dialogs = Dialogs::new();
        let mut status = Status::default();
        let controls = Controls::new();
        let offline = View::message("Reading USB", "FAT32");
        assert!(!dialogs.update(status, &controls, Some(&offline)));
        let peer = PeerName::from_report(b"DJControl Mix Ultra");
        status.peer = Some(peer);
        let mounted = View::default();
        assert!(dialogs.update(status, &controls, Some(&mounted)));
        assert_eq!(dialogs.current, Some((0, Notice::Connected(peer))));
        status.ticks = 200;
        assert!(dialogs.update(status, &controls, None));
        assert_eq!(dialogs.current, Some((200, Notice::Mounted)));
        status.ticks = 400;
        assert!(dialogs.update(status, &controls, Some(&mounted)));
        assert_eq!(dialogs.current, None);
        status.peer = None;
        assert!(dialogs.update(status, &controls, None));
        assert_eq!(dialogs.current, Some((400, Notice::Lost(peer))));
        assert!(!dialogs.update(status, &controls, Some(&offline)));
    }
}
