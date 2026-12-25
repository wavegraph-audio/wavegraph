//! One logical, read-only disk survives changes of the physical USB port.
//!
//! FAT and the decoders own their positions above this boundary. The port
//! owner can discard every part of a failed DMA session below it. Only one
//! sector request can be outstanding. Its LBA stays pending until the whole
//! sector has been read from a verified attachment.
//!
//! Both halves run under one select on CPU0. Neither half may outlive the
//! other. In particular never cancel a client read and reuse this exchange.
//! Neither the interrupt handlers nor CPU1 wait on this path.

use super::medium::Medium;
use core::{cell::Cell, convert::Infallible};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, signal::Signal};
use fm1_fat32::{BLOCK_SIZE, BlockDevice};

type Sector = [u8; BLOCK_SIZE];
type Slot<T> = Signal<NoopRawMutex, T>;

/// A new exchange for each logical mount prevents a late completion or
/// stale LOAD from crossing over to a replacement drive.
#[derive(Default)]
pub(super) struct Exchange {
    pub action: Cell<&'static str>,
    pub mounted: Cell<bool>,
    pub awaiting_root: Cell<bool>,
    capacity: Slot<u32>,
    request: Slot<u32>,
    reply: Slot<Sector>,
}

impl Exchange {
    pub async fn open(&self) -> impl BlockDevice<Error = Infallible> + '_ {
        Disk {
            exchange: self,
            blocks: self.capacity.wait().await,
        }
    }
}

struct Disk<'a> {
    exchange: &'a Exchange,
    blocks: u32,
}

impl BlockDevice for Disk<'_> {
    // A final transport error retires the whole exchange, even when the
    // filesystem is serving cached data. The owner selects that outcome
    // alongside the browser rather than asking each decoder to retry.
    type Error = Infallible;

    async fn num_blocks(&mut self) -> Result<u32, Self::Error> {
        Ok(self.blocks)
    }

    async fn read_block(&mut self, block: u32, dst: &mut Sector) -> Result<(), Self::Error> {
        self.exchange.request.signal(block);
        *dst = self.exchange.reply.wait().await;
        // Catalog lookup begins with the root. End the mount timeout
        // on its first successful read. Scanning a large, healthy
        // catalog may legitimately outlast the entire retry window.
        if self.exchange.awaiting_root.replace(false) {
            self.exchange.mounted.set(true);
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Server {
    blocks: Option<u32>,
    medium: Medium,
    pending: Option<u32>,
}

impl Server {
    pub fn has_pending(&self, exchange: &Exchange) -> bool {
        self.pending.is_some() || exchange.request.signaled()
    }

    pub fn attached_before(&self) -> bool {
        self.blocks.is_some()
    }

    pub fn identifiable(&self) -> bool {
        self.medium.identifiable()
    }

    /// A new physical drive is always disposable. Probe it directly, bypassing
    /// the logical disk and its cache. A different medium never gets the
    /// interrupted request.
    pub async fn attach<D: BlockDevice>(
        &mut self,
        exchange: &Exchange,
        drive: &mut D,
        scratch: &mut Sector,
    ) -> Result<bool, D::Error> {
        let blocks = drive.num_blocks().await?;
        if let Some(expected) = self.blocks {
            return Ok(blocks == expected && self.medium.matches(drive, scratch).await?);
        }
        self.blocks = Some(blocks);
        exchange.capacity.signal(blocks);
        Ok(true)
    }

    /// Cancellation while idle cannot lose a request. The signal retains
    /// it until this future takes it and records it without another await.
    pub async fn requested(&mut self, exchange: &Exchange) -> u32 {
        if let Some(block) = self.pending {
            return block;
        }
        let block = exchange.request.wait().await;
        self.pending = Some(block);
        block
    }

    /// Failed or cancelled DMA can leave arbitrary bytes in scratch.
    /// The consumer sees none of them. Complete the handoff in one poll.
    pub async fn transfer<D: BlockDevice>(
        &mut self,
        exchange: &Exchange,
        drive: &mut D,
        scratch: &mut Sector,
    ) -> Result<(), D::Error> {
        let block = self.requested(exchange).await;
        drive.read_block(block, scratch).await?;
        self.medium.record(block, scratch);
        self.pending = None;
        exchange.reply.signal(*scratch);
        Ok(())
    }
}

/// Wall-clock milliseconds on the USB task's monotonic timer. A successful
/// enumeration alone does not count as progress on a failed sector.
#[derive(Default)]
pub(super) struct Recovery {
    until: Option<u64>,
    failures: u8,
}

impl Recovery {
    const LIMIT: u64 = 8_000;

    pub fn deadline(&self, started: u64) -> u64 {
        self.until
            .unwrap_or_else(|| started.saturating_add(Self::LIMIT))
    }

    pub fn limit(&self) -> Option<u64> {
        self.until
    }

    pub fn recovered(&mut self) {
        *self = Self::default();
    }

    /// Only an incomplete mount of the same drive can carry its deadline
    /// to the next session. Retire it even on expiry so that a later good
    /// volume gets time to mount after the terminal error has been shown.
    pub fn retry_mount(&mut self, incomplete: bool, started: u64, now: u64) -> Option<u64> {
        if incomplete && let Some(ms) = self.retry(started, now) {
            return Some(ms);
        }
        self.recovered();
        None
    }

    /// Retry immediately once. Repeated failures cost progressively more
    /// time while a missing stick is being reseated. Cap at 400 ms so a
    /// returning drive gets another chance promptly. No competing hosts
    /// share this port, so there is no contention to spread with jitter.
    pub fn retry(&mut self, started: u64, now: u64) -> Option<u64> {
        let until = self.deadline(started);
        self.until = Some(until);
        let wait = match self.failures {
            0 => 0,
            1 => 50,
            2 => 100,
            3 => 200,
            _ => 400,
        };
        self.failures = self.failures.saturating_add(1);
        (now < until).then_some(wait.min(until.saturating_sub(now)))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use embassy_futures::{
        block_on,
        select::{Either, select},
    };
    use fm1_fat32::Volume;
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

    #[test]
    fn probes_never_move_a_failed_reads_deadline() {
        let mut recovery = Recovery::default();
        let start = 1_000;
        let limit = recovery.deadline(start);
        assert_eq!(limit, 9000);
        assert_eq!(recovery.limit(), None);
        // The original transfer took 500 ms. None of the following bus
        // resets, probes or failed reads can start a fresh eight seconds.
        for (at, wait) in [
            (1500, 0),
            (2400, 50),
            (3500, 100),
            (4500, 200),
            (5600, 400),
            (7520, 400),
            (8980, 20),
        ] {
            assert_eq!(
                recovery.retry(if at == 1500 { start } else { at }, at),
                Some(wait)
            );
            assert_eq!(recovery.deadline(at), limit);
            assert_eq!(recovery.limit(), Some(limit));
        }
        assert_eq!(recovery.retry(8999, 9000), None);
        recovery.recovered();
        assert_eq!(recovery.deadline(9000), 17_000);
        assert_eq!(recovery.retry(9000, 9100), Some(0));
    }

    #[test]
    fn a_failed_initial_mount_cannot_poison_the_next_drive() {
        let mut mount = Recovery::default();
        assert_eq!(mount.retry_mount(true, 0, 200), Some(0));
        assert_eq!(mount.retry_mount(true, 200, 7_990), Some(10));
        assert_eq!(mount.limit(), Some(8_000));
        assert_eq!(mount.retry_mount(true, 8_000, 8_000), None);
        assert_eq!(mount.limit(), None);
        assert_eq!(mount.retry_mount(true, 9_200, 9_400), Some(0));
        assert_eq!(mount.limit(), Some(17_200));
        assert_eq!(mount.retry_mount(false, 9_400, 9_500), None);
        assert_eq!(mount.limit(), None);
    }

    #[test]
    fn an_unclaimed_request_is_pending_during_reattachment() {
        let mut server = Server::default();
        let exchange = Exchange::default();
        assert!(!server.has_pending(&exchange));
        exchange.request.signal(57);
        assert!(server.has_pending(&exchange));
        assert_eq!(block_on(server.requested(&exchange)), 57);
        assert!(server.has_pending(&exchange));
    }

    /// A transfer can fail or hang after having dirtied the caller's
    /// whole sector. These bytes must never escape to the decoder.
    struct Interrupted(bool);
    impl BlockDevice for Interrupted {
        type Error = ();
        async fn num_blocks(&mut self) -> Result<u32, ()> {
            Ok(0)
        }
        async fn read_block(&mut self, _: u32, dst: &mut Sector) -> Result<(), ()> {
            dst.fill(0xa5);
            if self.0 {
                core::future::pending::<()>().await;
            }
            Err(())
        }
    }

    #[test]
    fn two_file_positions_survive_a_partial_read_and_cancelled_retry() {
        let first: Vec<u8> = (0..20_u8).flat_map(|n| [n; BLOCK_SIZE]).collect();
        let second: Vec<u8> = (30..50_u8).flat_map(|n| [n; BLOCK_SIZE]).collect();
        let image = fat32_image(
            true,
            &[
                FileSpec {
                    name: "A.WAV",
                    short: "A       WAV",
                    long: false,
                    data: &first,
                },
                FileSpec {
                    name: "B.WAV",
                    short: "B       WAV",
                    long: false,
                    data: &second,
                },
            ],
        );
        let exchange = Exchange::default();
        let restored = Cell::new(false);
        let client = async {
            exchange.action.set("MOUNT");
            let mut volume = Volume::mount(exchange.open().await).await.expect("volume");
            assert!(!exchange.mounted.get());
            exchange.awaiting_root.set(true);
            let mut files = [
                volume.open_file("A.WAV").await.expect("first file"),
                volume.open_file("B.WAV").await.expect("second file"),
            ];
            assert!(exchange.mounted.get());
            exchange.action.set("AUDIO");
            // Interleave unaligned reads. A replay at the wrong offset,
            // skipped sector or duplicated output changes the final bytes.
            let mut result = [Vec::new(), Vec::new()];
            for _ in 0..16 {
                for (file, bytes) in files.iter_mut().zip(&mut result) {
                    let mut chunk = [0_u8; 640];
                    let n = volume.read_file(file, &mut chunk).await.expect("read");
                    assert_eq!(n, chunk.len());
                    bytes.extend_from_slice(&chunk);
                    assert_eq!(file.position(), u64::try_from(bytes.len()).expect("length"));
                }
            }
            assert_eq!(result, [first, second]);
        };
        let service = async {
            let mut server = Server::default();
            let mut drive = RamCard::new(image.clone());
            let mut scratch = [0; BLOCK_SIZE];
            assert!(!server.attached_before());
            assert!(
                server
                    .attach(&exchange, &mut drive, &mut scratch)
                    .await
                    .expect("mount")
            );
            assert!(server.attached_before());
            let mut reads = 0_usize;
            loop {
                let pending = server.requested(&exchange).await;
                if exchange.action.get() == "AUDIO" {
                    reads = reads.saturating_add(1);
                }
                if reads == 6 {
                    assert_eq!(exchange.action.get(), "AUDIO");
                    assert!(server.identifiable());
                    assert!(
                        server
                            .transfer(&exchange, &mut Interrupted(false), &mut scratch)
                            .await
                            .is_err()
                    );
                    assert!(server.has_pending(&exchange));
                    assert!(exchange.reply.try_take().is_none());

                    // A new device with equal capacity and a different
                    // volume ID must not see any replayed request.
                    let mut changed = image.clone();
                    changed[32 * BLOCK_SIZE + 67] ^= 1;
                    for other in [changed, Vec::new()] {
                        assert!(
                            !server
                                .attach(&exchange, &mut RamCard::new(other), &mut scratch)
                                .await
                                .expect("probe")
                        );
                    }
                    assert_eq!(server.requested(&exchange).await, pending);
                    drive = RamCard::new(image.clone());
                    assert!(
                        server
                            .attach(&exchange, &mut drive, &mut scratch)
                            .await
                            .expect("reattach")
                    );

                    // Drop a hung read, just as the physical deadline
                    // drops a connection. A second reattach must still
                    // retry the one original request.
                    let mut hung = Interrupted(true);
                    assert!(matches!(
                        select(
                            server.transfer(&exchange, &mut hung, &mut scratch),
                            core::future::ready(())
                        )
                        .await,
                        Either::Second(())
                    ));
                    assert_eq!(scratch, [0xa5; BLOCK_SIZE]);
                    assert!(exchange.reply.try_take().is_none());
                    drive = RamCard::new(image.clone());
                    assert!(
                        server
                            .attach(&exchange, &mut drive, &mut scratch)
                            .await
                            .expect("retry")
                    );
                    assert_eq!(server.requested(&exchange).await, pending);
                    restored.set(true);
                }
                server
                    .transfer(&exchange, &mut drive, &mut scratch)
                    .await
                    .expect("read");
                assert!(!server.has_pending(&exchange));
            }
        };
        assert!(matches!(
            block_on(select(client, service)),
            Either::First(())
        ));
        assert!(restored.get());
    }
}
