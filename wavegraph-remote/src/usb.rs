use crate::{Transport, protocol};
use alloc::{sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use fm1_usb::{Device, MidiConnection, MidiPorts};
use std::{
    io,
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
};

// A factory v2 graph is 74 records. Leave room for a late graph and its
// retry even if the client hasn't been scheduled to filter the old ID yet.
const REPLY_CAPACITY: usize = 256;

fn queue_replies(sender: &SyncSender<Vec<u8>>, overflow: &AtomicBool, bytes: &[u8]) {
    // A MIDI backend can group adjacent SysEx messages in one callback.
    // Apply the size bound and namespace check to each individual frame.
    for group in bytes.split_inclusive(|&b| b == 0xf7) {
        // Channel messages and realtime bytes can precede the next SysEx.
        let Some(start) = group.iter().position(|&b| b == 0xf0) else {
            continue;
        };
        let message = &group[start..];
        if !protocol::is_remote(message) {
            continue;
        }
        if message.len() > protocol::MAX_FRAME
            || matches!(
                sender.try_send(message.to_vec()),
                Err(TrySendError::Full(_))
            )
        {
            overflow.store(true, Ordering::Release);
            return;
        }
    }
}

/// Bidirectional FM-1 MIDI connection using the system MIDI driver.
///
/// Only WaveGraph remote replies enter the bounded receive queue. Other musical
/// MIDI and USB log traffic remain independent. Callback overflow fails a query
/// explicitly instead of silently accepting an incomplete snapshot.
pub struct UsbTransport {
    connection: MidiConnection,
    replies: Receiver<Vec<u8>>,
    overflow: Arc<AtomicBool>,
}

impl core::fmt::Debug for UsbTransport {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("UsbTransport").finish_non_exhaustive()
    }
}

impl UsbTransport {
    /// Check for an FM-1 without opening MIDI ports or sending discovery messages.
    ///
    /// A configured name must select both MIDI directions. Automatic detection
    /// requires the USB development ID and checks for the FM-1 name on the
    /// USB product or its MIDI ports. Some hosts report a generic USB name.
    #[must_use]
    pub fn is_present(port: Option<&str>) -> bool {
        if let Some(name) = port {
            return MidiPorts::by_name(name).is_ok();
        }
        Device::find().is_ok_and(|device| {
            device
                .info()
                .product_string()
                .is_some_and(|name| name.to_ascii_lowercase().contains("fm-1"))
                || MidiPorts::by_name("FM-1").is_ok()
        })
    }

    /// Open a named MIDI pair, or use `fm1-usb` automatic device/log discovery.
    ///
    /// A name bypasses the log probe and can select firmware without logging.
    /// Discovery is performed on the control thread, never the audio callback.
    /// `timeout` bounds each log-discovery request, not the entire connection
    /// attempt: automatic discovery can probe multiple ports and make multiple
    /// requests per port. A named port skips those requests.
    ///
    /// # Errors
    /// Returns an error for a missing/ambiguous device or unavailable MIDI ports.
    pub fn connect(port: Option<&str>, timeout: Duration) -> io::Result<Self> {
        let ports = if let Some(name) = port {
            MidiPorts::by_name(name)?
        } else {
            Device::find()?.log_ports(None, timeout)?.0
        };
        Self::open(&ports)
    }

    /// Open a previously selected pair of FM-1 MIDI ports.
    ///
    /// # Errors
    /// Returns an error if either MIDI port cannot be opened.
    pub fn open(ports: &MidiPorts) -> io::Result<Self> {
        let (sender, replies) = mpsc::sync_channel(REPLY_CAPACITY);
        let overflow = Arc::new(AtomicBool::new(false));
        let callback_overflow = Arc::clone(&overflow);
        let connection = ports.connect(move |_, message| {
            queue_replies(&sender, &callback_overflow, message);
        })?;
        Ok(Self {
            connection,
            replies,
            overflow,
        })
    }

    fn check_overflow(&self) -> io::Result<()> {
        if self.overflow.swap(false, Ordering::AcqRel) {
            for _ in 0..REPLY_CAPACITY {
                if self.replies.try_recv().is_err() {
                    break;
                }
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "WaveGraph reply queue overflowed or a reply was oversized; retry discovery",
            ));
        }
        Ok(())
    }
}

impl Transport for UsbTransport {
    fn send(&mut self, message: &[u8]) -> io::Result<()> {
        self.connection.send(message)
    }

    fn receive(&mut self, timeout: Duration) -> io::Result<Vec<u8>> {
        self.check_overflow()?;
        let received = self.replies.recv_timeout(timeout);
        // A dropped oversized reply does not wake recv_timeout. Attribute the
        // error to this query even if it happened while the receiver waited.
        self.check_overflow()?;
        received.map_err(|error| match error {
            RecvTimeoutError::Timeout => {
                io::Error::new(io::ErrorKind::TimedOut, "MIDI receive timed out")
            }
            RecvTimeoutError::Disconnected => {
                io::Error::new(io::ErrorKind::BrokenPipe, "MIDI connection closed")
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v2::{self, Reply};

    #[test]
    fn accepts_a_burst_of_separate_or_grouped_replies_in_order() {
        let (sender, replies) = mpsc::sync_channel(REPLY_CAPACITY);
        let overflow = AtomicBool::new(false);
        let mut batch = vec![vec![0xf0, 0x7d, 1, 0xf7]];
        for id in 1..=148 {
            let mut frame = [0; protocol::MAX_FRAME];
            let len = v2::encode_reply(id, Reply::End, &mut frame).expect("end record");
            batch.push(vec![0x90, 60, 100, 0xf8]);
            batch.push(frame[..len].to_vec());
        }
        for messages in [1, 3, batch.len()] {
            for chunk in batch.chunks(messages) {
                queue_replies(&sender, &overflow, &chunk.concat());
            }
            assert!(!overflow.load(Ordering::Acquire));
            for expected in 1..=148 {
                let frame = replies.try_recv().expect("queued reply");
                assert_eq!(protocol::request_id(&frame), Ok(expected));
            }
            assert!(replies.try_recv().is_err());
        }
    }

    #[test]
    fn rejects_oversized_frames_and_full_queues() {
        let (sender, replies) = mpsc::sync_channel(1);
        let overflow = AtomicBool::new(false);
        let mut frame = [0; protocol::MAX_FRAME + 1];
        let len = v2::encode_reply(1, Reply::End, &mut frame).expect("end record");
        frame[len - 1] = 0;
        frame[protocol::MAX_FRAME] = 0xf7;
        queue_replies(&sender, &overflow, &frame);
        assert!(overflow.swap(false, Ordering::AcqRel));
        assert!(replies.try_recv().is_err());
        frame[len - 1] = 0xf7;
        queue_replies(&sender, &overflow, &frame[..len]);
        queue_replies(&sender, &overflow, &frame[..len]);
        assert!(overflow.load(Ordering::Acquire));
    }
}
