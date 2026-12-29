//! A possible computer must configure USB MIDI before it displaces a drive.
//! Keep polling through sleep so the BSP can distinguish a suspended host
//! from a removed cable. Only the explicit Hub build can hand off an update.

use core::task::Poll;
use fm1::{usb::Attachment, usb_midi::EnumerationStage};

#[cfg(target_os = "none")]
use embassy_time::{Instant, Timer};
#[cfg(target_os = "none")]
use fm1::usb_midi::{Identity, MidiDevice, PacketBuffer, UsbPort, update::FirmwareUpdate};

/// The drive backoff only delays a new host attempt. Keep sampling the
/// socket at the BSP's cadence so a computer can interrupt the wait.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Next {
    Wait,
    Drive,
    TryMidi,
    Reprobe,
    Unsupported,
    Expired,
}

#[derive(Default)]
pub(super) struct Search {
    drive_after: u64,
    drive: bool,
}

impl Search {
    pub(super) fn after(drive_after: u64) -> Self {
        Self {
            drive_after,
            drive: false,
        }
    }

    pub(super) fn observe(
        &mut self,
        now: u64,
        deadline: Option<u64>,
        event: Option<Attachment>,
    ) -> Next {
        if deadline.is_some_and(|end| now >= end) {
            return Next::Expired;
        }
        // The probe only announces changes. Remember a debounced drive
        // during backoff, but cancel it immediately on a different peer.
        if let Some(event) = event {
            // After a detector fault the BSP can silently regain the
            // same peer. Re-arm a pending drive to demand a fresh event.
            if self.drive && event == Attachment::Unstable {
                self.drive = false;
                return Next::Reprobe;
            }
            self.drive = event == Attachment::FullSpeed;
            match event {
                Attachment::HostPullDown => return Next::TryMidi,
                Attachment::LowSpeed if deadline.is_none() => return Next::Unsupported,
                _ => {}
            }
        }
        if self.drive && now >= self.drive_after {
            Next::Drive
        } else {
            Next::Wait
        }
    }
}

/// A charger can look like a host to the passive probe. Allow at most two
/// seconds for configuration, even across repeated resets. A drive being
/// recovered has its own absolute deadline on the same millisecond clock.
struct Attempt {
    until: u64,
}

impl Attempt {
    fn new(now: u64, recovery: Option<u64>) -> Self {
        let until = now.saturating_add(2_000);
        Self {
            until: recovery.unwrap_or(until).min(until),
        }
    }

    fn observe(&self, now: u64, stage: EnumerationStage, unplugged: bool) -> Poll<bool> {
        // During suspend the BSP can detect removal from D- even while
        // the last reported enumeration milestone still says Suspended.
        if unplugged {
            return Poll::Ready(false);
        }
        match stage {
            EnumerationStage::Configured | EnumerationStage::Suspended => Poll::Ready(true),
            _ if now >= self.until => Poll::Ready(false),
            _ => Poll::Pending,
        }
    }
}

/// Wait only while the host has no configuration. A reset after a successful
/// connection gets a fresh attempt, independent of the old drive deadline.
#[cfg(target_os = "none")]
pub(super) async fn configured(usb: &mut MidiDevice, deadline: Option<u64>) -> bool {
    let attempt = Attempt::new(Instant::now().as_millis(), deadline);
    loop {
        let gone = usb.poll_for_disconnect();
        let stage = usb.status().stage;
        if let Poll::Ready(connected) = attempt.observe(Instant::now().as_millis(), stage, gone) {
            return connected;
        }
        Timer::after_millis(1).await;
    }
}

/// Select device mode without lending the port to a cancellable future.
#[cfg(target_os = "none")]
pub(super) fn begin(port: UsbPort) -> MidiDevice {
    let id = Identity {
        vendor_id: 0x1209,
        product_id: 1,
        manufacturer: "fm1-rust",
        product: "WaveGraph DJFM FM-1",
    };
    // SAFETY: The browser qualifies the FM-1 (0x6f01) before probing.
    // CPU0 owns USB0 and the idle WL82 copy engine. Both peripheral
    // interrupt sources are masked. The optional host vector is inert
    // outside an active storage loan and the role handoff reset USB0.
    // USB0 stays within permanent guarded 2 KiB RX and 68-byte TX areas.
    // The copy engine alone accesses its private descriptor and staging.
    // Fresh DONE and SSYNC retire each 16/68-byte copy. On failure the
    // panic handler parks until retirement. The loader must quiesce both
    // masters before SRAM reuse on reset.
    unsafe { port.into_midi_with_dma_copy(id) }
}

#[cfg(target_os = "none")]
pub(super) async fn run(
    usb: &mut MidiDevice,
    mut report: impl FnMut(crate::startup::Midi),
) -> Option<FirmwareUpdate> {
    use crate::startup::Midi as State;
    let mut hub = FirmwareUpdate::new();
    let mut shown = None;
    loop {
        let state = if usb.session().is_some() {
            // An empty batch still retries a busy identity reply. The BSP
            // discards old requests on session changes. Keep the same
            // updater and device together until the final session check.
            let mut rx = PacketBuffer::default();
            let events = usb.receive(&mut rx);
            if hub.service(usb, events) {
                if cfg!(djfm_hub) {
                    return Some(hub);
                }
                State::Blocked
            } else {
                State::Ready
            }
        } else {
            State::Suspended
        };
        if shown != Some(state) {
            report(state);
            shown = Some(state);
        }
        // Yield to Bluetooth and the panel between bounded USB polls.
        Timer::after_millis(1).await;
        if !configured(usb, None).await {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Attachment, Attempt, EnumerationStage as Stage, Next, Poll, Search};

    #[test]
    fn idle_socket_waits_indefinitely_and_accepts_either_peer() {
        let mut search = Search::default();
        for event in [None, Some(Attachment::Unstable), Some(Attachment::Detached)] {
            assert_eq!(search.observe(90_000, None, event), Next::Wait);
        }
        assert_eq!(
            search.observe(90_010, None, Some(Attachment::HostPullDown)),
            Next::TryMidi
        );
        assert_eq!(
            search.observe(90_020, None, Some(Attachment::FullSpeed)),
            Next::Drive
        );
    }

    #[test]
    fn computer_preempts_storage_backoff_without_spending_the_recovery_budget() {
        let mut search = Search::after(400);
        let limit = Some(8_000);
        assert_eq!(
            search.observe(125, limit, Some(Attachment::FullSpeed)),
            Next::Wait
        );
        assert_eq!(
            search.observe(260, limit, Some(Attachment::HostPullDown)),
            Next::TryMidi
        );
        let attempt = Attempt::new(260, limit);
        assert_eq!(
            attempt.observe(310, Stage::Configured, false),
            Poll::Ready(true)
        );
        // If this was a charger, no earlier drive candidate survives.
        assert_eq!(search.observe(2_260, limit, None), Next::Wait);
    }

    #[test]
    fn a_fault_invalidates_a_queued_drive_until_it_is_debounced_again() {
        let mut search = Search::after(400);
        let limit = Some(8_000);
        assert_eq!(
            search.observe(125, limit, Some(Attachment::FullSpeed)),
            Next::Wait
        );
        assert_eq!(
            search.observe(380, limit, Some(Attachment::Unstable)),
            Next::Reprobe
        );
        assert_eq!(search.observe(400, limit, None), Next::Wait);
        assert_eq!(
            search.observe(520, limit, Some(Attachment::FullSpeed)),
            Next::Drive
        );
    }

    #[test]
    fn returning_drive_respects_backoff_and_the_absolute_read_deadline() {
        let mut search = Search::after(400);
        let limit = Some(8_000);
        assert_eq!(
            search.observe(125, limit, Some(Attachment::FullSpeed)),
            Next::Wait
        );
        assert_eq!(search.observe(400, limit, None), Next::Drive);
        assert_eq!(
            search.observe(401, limit, Some(Attachment::Detached)),
            Next::Wait
        );
        assert_eq!(
            search.observe(402, limit, Some(Attachment::LowSpeed)),
            Next::Wait
        );
        assert_eq!(
            search.observe(8_000, limit, Some(Attachment::FullSpeed)),
            Next::Expired
        );
    }

    #[test]
    fn partial_enumeration_never_retires_a_drive_or_extends_recovery() {
        let attempt = Attempt::new(7_500, Some(8_000));
        assert_eq!(attempt.observe(7_510, Stage::Reset, false), Poll::Pending);
        assert_eq!(
            attempt.observe(7_990, Stage::Addressed, false),
            Poll::Pending
        );
        assert_eq!(
            attempt.observe(8_000, Stage::Setup, false),
            Poll::Ready(false)
        );
    }

    #[test]
    fn sleep_retains_configuration_until_the_bsp_confirms_unplug() {
        let attempt = Attempt::new(7_500, Some(8_000));
        assert_eq!(
            attempt.observe(7_999, Stage::Configured, false),
            Poll::Ready(true)
        );
        assert_eq!(
            attempt.observe(90_000, Stage::Suspended, false),
            Poll::Ready(true)
        );
        assert_eq!(
            attempt.observe(90_100, Stage::Suspended, true),
            Poll::Ready(false)
        );
    }

    #[test]
    fn charger_and_unconfigured_bus_reset_have_the_same_bound() {
        for recovery in [Some(8_000), None] {
            let attempt = Attempt::new(100, recovery);
            assert_eq!(
                attempt.observe(2_099, Stage::Attached, false),
                Poll::Pending
            );
            assert_eq!(
                attempt.observe(2_100, Stage::Reset, false),
                Poll::Ready(false)
            );
        }
    }
}
