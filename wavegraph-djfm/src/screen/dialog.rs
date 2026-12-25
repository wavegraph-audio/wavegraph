//! Persistent failures only. Keep the modal appearance local to the
//! LCD so no notification consumes a transport or platter gesture.
use super::*;
use crate::radio::PeerName;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Notice {
    Lost(PeerName),
    #[cfg(feature = "browser")]
    Usb(&'static str, &'static str),
    #[cfg(feature = "browser")]
    Rejected(usize, crate::stream::State),
}

#[derive(Debug)]
pub(super) struct Dialogs {
    peer: Option<PeerName>,
    current: Option<(u32, Notice)>,
    #[cfg(feature = "browser")]
    usb_error: bool,
    lost: Option<(u32, PeerName)>,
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
            usb_error: false,
            lost: None,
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

        // Only a MIDI-ready peer can be lost. Suppress short gaps,
        // failed probes and a stale alert after a successful reconnect.
        if let Some(peer) = status.peer {
            self.peer = Some(peer);
            self.lost = None;
            if matches!(self.current, Some((_, Notice::Lost(_)))) {
                self.current = None;
            }
        } else if let Some(peer) = self.peer.take() {
            self.lost = Some((now, peer));
        }

        #[cfg(feature = "browser")]
        {
            // The storage task has already retried. Announce one error
            // per failure, even while fresh probes continue in the background.
            if let Some(page) = page {
                if page.usb_error
                    && !self.usb_error
                    && let Some((title, hint)) = page.offline
                {
                    self.current = Some((now, Notice::Usb(title, hint)));
                } else if !page.usb_error && matches!(self.current, Some((_, Notice::Usb(..)))) {
                    self.current = None;
                }
                self.usb_error = page.usb_error;
            }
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
                } else if self.shown[i] != Some(deck.cue) && self.current.is_none() {
                    self.shown[i] = Some(deck.cue);
                    self.current = Some((now, Notice::Rejected(i, deck.usb_audio)));
                }
            }

            if self.home != input.home {
                self.home = input.home;
                self.lost = None;
                self.current = None;
            } else if controls.startup == crate::startup::Startup::Standalone {
                self.lost = None;
            }
        }
        if let Some((at, peer)) = self.lost
            && self.current.is_none()
            && now.wrapping_sub(at) >= fm1::time::Timers::TICK_HZ
        {
            self.current = Some((now, Notice::Lost(peer)));
            self.lost = None;
        }
        before != self.current
    }

    /// On a transition the caller rebuilds the underlying frame once.
    /// During animation repaint over intersecting dirty rectangles before
    /// SPI reads them, leaving the other retained pixels untouched.
    pub(super) fn paint(&self, canvas: &mut Canvas<'_, impl Stored>, dirty: &[Option<Area>]) {
        let Some((_, notice)) = &self.current else {
            return;
        };
        if !dirty.iter().flatten().any(|a| a.y < 157 && a.y + a.h > 83) {
            return;
        }
        let (kind, title, detail, accent) = match notice {
            Notice::Lost(peer) => ("BLUETOOTH MIDI", "Connection lost", peer.label(), APRICOT),
            #[cfg(feature = "browser")]
            Notice::Rejected(i, state) => {
                let Some((_, title, detail)) = state.problem() else {
                    return;
                };
                (["DECK A", "DECK B"][*i], title, detail, APRICOT)
            }
            #[cfg(feature = "browser")]
            Notice::Usb(title, hint) => ("USB STORAGE", *title, *hint, APRICOT),
        };
        canvas.rect(14, 83, 212, 74, BLACK);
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
    fn success_is_quiet_and_short_gaps_never_open_a_dialog() {
        let mut dialogs = Dialogs::new();
        let mut status = Status::default();
        let controls = Controls::new();
        let peer = PeerName::from_report(b"DJControl Mix Ultra");
        status.peer = Some(peer);
        assert!(!dialogs.update(status, &controls, Some(&View::default())));
        status.peer = None;
        assert!(!dialogs.update(status, &controls, None));
        status.ticks = 99;
        status.peer = Some(peer);
        assert!(!dialogs.update(status, &controls, None));
        status.ticks = 200;
        assert!(!dialogs.update(status, &controls, None));
        assert_eq!(dialogs.current, None);
    }

    #[test]
    fn persistent_usb_error_is_shown_once_until_recovery() {
        let mut dialogs = Dialogs::new();
        let mut status = Status::default();
        let controls = Controls::new();
        let mut page = View::message("USB read failed", "Check drive");
        assert!(!dialogs.update(status, &controls, Some(&page)));
        page.usb_error = true;
        assert!(dialogs.update(status, &controls, Some(&page)));
        assert!(matches!(dialogs.current, Some((_, Notice::Usb(..)))));
        status.ticks = 201;
        assert!(dialogs.update(status, &controls, Some(&page)));
        assert!(!dialogs.update(status, &controls, Some(&page)));
        assert_eq!(dialogs.current, None);
        assert!(!dialogs.update(status, &controls, Some(&View::default())));
        assert!(dialogs.update(status, &controls, Some(&page)));
        assert!(dialogs.update(status, &controls, Some(&View::default())));
        assert_eq!(dialogs.current, None);
    }
}
