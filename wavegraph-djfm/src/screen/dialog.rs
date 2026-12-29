//! Persistent failures and brief feedback for rejected SYNC presses.
//! Keep notices local to the LCD so they never consume a gesture.
use super::*;
#[cfg(feature = "browser")]
use crate::controls::SyncUnavailable;
use crate::radio::PeerName;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Notice {
    Lost(PeerName),
    #[cfg(feature = "browser")]
    Usb(&'static str, &'static str),
    #[cfg(feature = "browser")]
    Rejected(usize, crate::stream::State),
    #[cfg(feature = "browser")]
    Sync(SyncUnavailable),
}

impl Notice {
    fn duration(self) -> u32 {
        #[cfg(feature = "browser")]
        if matches!(self, Self::Sync(_)) {
            return fm1::time::Timers::TICK_HZ;
        }
        2 * fm1::time::Timers::TICK_HZ
    }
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
    #[cfg(feature = "browser")]
    sync_sequence: u8,
}

/// Keep fractional rates exact. A rejected 48,001 Hz file must never
/// look like 48 kHz on the LCD. The longest u32 fits in 23 cells.
#[cfg(feature = "browser")]
fn detected_rate(hz: u32) -> heapless::String<24> {
    let mut line = heapless::String::new();
    let khz = hz / 1000;
    let fraction = hz % 1000;
    if fraction == 0 {
        write!(line, "Detected {khz} kHz")
    } else if fraction.is_multiple_of(100) {
        write!(line, "Detected {khz}.{} kHz", fraction / 100)
    } else {
        write!(line, "Detected {hz} Hz")
    }
    .expect("rate fits the dialog");
    line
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
            #[cfg(feature = "browser")]
            sync_sequence: 0,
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
        if self
            .current
            .is_some_and(|(at, notice)| now.wrapping_sub(at) >= notice.duration())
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
            // Consume each request once. Success clears an old hint
            // immediately. A USB, decoder, or link failure takes priority.
            let (sequence, reason) = controls.sync_notice;
            let requested = sequence != self.sync_sequence;
            self.sync_sequence = sequence;
            if requested && matches!(self.current, Some((_, Notice::Sync(_)))) {
                self.current = None;
            }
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
            } else {
                if controls.startup == crate::startup::Startup::Standalone {
                    self.lost = None;
                }
                if requested
                    && self.current.is_none()
                    && let Some(reason) = reason
                {
                    self.current = Some((now, Notice::Sync(reason)));
                }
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
        #[cfg(feature = "browser")]
        let rate;
        let (kind, title, detail, accent) = match notice {
            Notice::Lost(peer) => ("BLUETOOTH MIDI", "Connection lost", peer.label(), APRICOT),
            #[cfg(feature = "browser")]
            Notice::Rejected(i, state) => {
                let Some((_, title, detail)) = state.problem() else {
                    return;
                };
                let detail = if let Some(hz) = state.rejected_rate() {
                    rate = detected_rate(hz);
                    rate.as_str()
                } else {
                    detail
                };
                (["DECK A", "DECK B"][*i], title, detail, APRICOT)
            }
            #[cfg(feature = "browser")]
            Notice::Usb(title, hint) => ("USB STORAGE", *title, *hint, APRICOT),
            #[cfg(feature = "browser")]
            Notice::Sync(reason) => {
                let hint = match reason {
                    SyncUnavailable::Tracks => "Both decks need a ready track",
                    SyncUnavailable::Analysis => "BPM analysis incomplete",
                    SyncUnavailable::Range => "Outside +/-8% tempo range",
                };
                ("TEMPO", "SYNC UNAVAILABLE", hint, APRICOT)
            }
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
    fn seq_explains_missing_tracks_and_refreshes_analysis_hint_for_one_second() {
        use fm1_controls::{
            Button,
            buttons::{Animation, FunctionButtonId as Id},
        };
        let mut c = Controls::boot();
        c.startup = crate::startup::Startup::Running;
        assert!(c.load_usb(0));
        c.decks[0].usb_audio = crate::stream::State::Ready;
        assert_eq!(c.buttons()[Id::Seq].animation(), Some(Animation::Dim));
        let press = |c: &mut Controls| c.apply(|b| b == Button::Seq, |_| false, |_| 0);
        let mut dialogs = Dialogs::new();
        let mut status = Status {
            ticks: u32::MAX - 99,
            ..Status::default()
        };
        press(&mut c);
        assert!(dialogs.update(status, &c, None));
        assert_eq!(
            dialogs.current,
            Some((status.ticks, Notice::Sync(SyncUnavailable::Tracks)))
        );

        assert!(c.load_usb(1));
        c.decks[1].usb_audio = crate::stream::State::Ready;
        c.set_bpm(1, 12_000);
        for at in [u32::MAX - 75, u32::MAX - 25] {
            status.ticks = at;
            press(&mut c);
            assert!(dialogs.update(status, &c, None));
            assert_eq!(
                dialogs.current,
                Some((at, Notice::Sync(SyncUnavailable::Analysis)))
            );
        }
        status.ticks = 73;
        assert!(!dialogs.update(status, &c, None));
        status.ticks = 74;
        assert!(dialogs.update(status, &c, None));
        assert_eq!(dialogs.current, None);
        assert!(!dialogs.update(status, &c, None));

        press(&mut c);
        assert!(dialogs.update(status, &c, None));
        c.estimate_bpm(0, 12_300);
        press(&mut c);
        assert!(dialogs.update(status, &c, None));
        assert_eq!(dialogs.current, None);
        assert!(c.sync_active());
        assert_eq!(c.decks.map(|d| d.playing), [false; 2]);
        assert_eq!(c.buttons()[Id::Seq].animation(), Some(Animation::Steady));
    }

    #[test]
    fn seq_retries_only_a_stopped_range_failure_before_showing_a_notice() {
        use fm1_controls::Button;

        let mut c = Controls::new();
        for i in 0..2 {
            assert!(c.load_usb(i));
            c.decks[i].usb_audio = crate::stream::State::Ready;
        }
        c.set_bpm(0, 12_000);
        c.focus = 0;
        let press = |c: &mut Controls| c.apply(|b| b == Button::Seq, |_| false, |_| 0);
        let mut dialogs = Dialogs::new();
        let status = Status::default();
        let range = Notice::Sync(SyncUnavailable::Range);
        // At 130 the reverse direction works. At 140 both rates must
        // change. Neither fallback may touch a running mix.
        for bpm in [13_000, 14_000] {
            c.set_bpm(1, bpm);
            for playing in [[true, false], [false, true], [true, true]] {
                c.decks[0].playing = playing[0];
                c.decks[1].playing = playing[1];
                let before = c.decks;
                press(&mut c);
                dialogs.update(status, &c, None);
                assert_eq!(c.decks, before);
                assert_eq!(dialogs.current, Some((status.ticks, range)));
            }
        }

        // At -8%, 140.87 still plays at 129.6004 BPM, just above
        // 120 at +8%. Even though the LCD rounds both to 129.6, refuse.
        c.decks[0].playing = false;
        c.decks[1].playing = false;
        c.set_bpm(1, 14_087);
        let before = c.decks;
        press(&mut c);
        assert_eq!(c.sync_notice.1, Some(SyncUnavailable::Range));
        assert_eq!(c.decks, before);
        dialogs.update(status, &c, None);
        assert_eq!(dialogs.current, Some((status.ticks, range)));

        // One press at 120 and 140 now clears the hint and links both.
        c.set_bpm(1, 14_000);
        press(&mut c);
        assert!(dialogs.update(status, &c, None));
        assert_eq!(dialogs.current, None);
        assert_eq!(c.decks.map(|d| d.pitch), [77, -77]);
        assert_eq!(c.decks.map(|d| d.bpm_tenths(0)), [1292; 2]);
    }

    #[test]
    fn rate_notice_keeps_the_rejected_clock_and_the_short_label() {
        use crate::stream::{Format, State};

        let state = State::Unsupported(Format::Rate(96_000));
        assert_eq!(state.issue(), Some("RATE"));
        let (_, title, _) = state.problem().expect("load error");
        assert_eq!(title, "It's not 44.1 / 48 kHz");
        let hz = state.rejected_rate().expect("valid header");
        assert_eq!(detected_rate(hz).as_str(), "Detected 96 kHz");
        assert_eq!(detected_rate(88_200).as_str(), "Detected 88.2 kHz");
        assert_eq!(detected_rate(48_001).as_str(), "Detected 48001 Hz");
        assert_eq!(detected_rate(u32::MAX).as_str(), "Detected 4294967295 Hz");
        assert_eq!(State::Unsupported(Format::Rate(0)).rejected_rate(), None);
    }

    #[test]
    fn load_errors_expire_once_per_deck_and_cue() {
        use crate::stream::{Format, State};

        let mut dialogs = Dialogs::new();
        let mut status = Status::default();
        let mut controls = Controls::new();
        let failure = State::Unsupported(Format::Rate(96_000));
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
