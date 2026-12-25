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
use core::{
    cell::Cell,
    convert::Infallible,
    pin::Pin,
    task::{Context, Poll, Waker},
};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, signal::Signal};
use fm1_fat32::{BLOCK_SIZE, BlockDevice};

type Sector = [u8; BLOCK_SIZE];
type Slot<T> = Signal<NoopRawMutex, T>;

// Allow one eighth of a millisecond between checks by the enclosing
// service task. At 24 MHz this is 3,000 timer ticks, about 1/23 of a
// 128-frame audio block. A single poll can run past this soft limit.
const READ_TICKS: u32 = fm1::time::Timers::CRYSTAL_HZ / 8_000;
const POLL_LIMIT: usize = 32;

/// Poll one physical READ without unwinding the entire storage task for
/// every USB packet. The FM-1 bulk driver checks the controller and wakes
/// itself while waiting. A two-sector read has 16 data packets of 64 bytes.
///
/// Coalesce those wakes only inside the audio transfer. On either limit
/// we schedule the real task unconditionally, so even a stalled clock or
/// a lost inner wake cannot strand the transfer. The outer task still owns
/// timeouts and reconnection. Panel and DAC interrupts remain enabled.
#[inline(never)]
pub(super) fn poll_read<F: Future>(
    mut read: Pin<&mut F>,
    cx: &mut Context<'_>,
    audio: bool,
    mut cycles: impl FnMut() -> u32,
) -> Poll<F::Output> {
    if !audio {
        return read.poll(cx);
    }

    let start = cycles();
    let mut local = Context::from_waker(Waker::noop());
    for _ in 0..POLL_LIMIT {
        if let Poll::Ready(result) = read.as_mut().poll(&mut local) {
            return Poll::Ready(result);
        }
        // The free-running timer wraps about every 179 seconds.
        if cycles().wrapping_sub(start) >= READ_TICKS {
            break;
        }
    }
    cx.waker().wake_by_ref();
    Poll::Pending
}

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
    // Leave this set across a failed or cancelled two-sector transfer.
    // Replay just the requested sector and keep using singles on this mount.
    single_only: bool,
}

/// Only the physical connection owns read-ahead. Losing a port drops
/// both the data and the prediction before any reattachment probes.
pub(super) struct ReadBuffer {
    pub sectors: [Sector; 2],
    next: Option<u32>,
    cached: bool,
}

impl ReadBuffer {
    pub const fn new() -> Self {
        Self {
            sectors: [[0; BLOCK_SIZE]; 2],
            next: None,
            cached: false,
        }
    }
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

    /// FAT still requests one sector at a time. Once audio reads become
    /// sequential, amortize the USB command and status packets over two
    /// sectors. Never assume that the next FAT cluster is contiguous.
    pub async fn transfer<E>(
        &mut self,
        exchange: &Exchange,
        buffer: &mut ReadBuffer,
        mut fetch: impl AsyncFnMut(u32, &mut [Sector]) -> Result<(), E>,
    ) -> Result<(), E> {
        let block = self.requested(exchange).await;
        let audio = exchange.action.get() == "AUDIO";
        let sequential = audio && buffer.next == Some(block);
        let hit = sequential && buffer.cached;
        buffer.cached = false;
        buffer.next = None;
        if !hit {
            // Check the device boundary, including the maximum LBA.
            // No bytes become visible until the complete READ succeeds.
            let pair = sequential
                && !self.single_only
                && self.blocks.is_some_and(|n| block < n.saturating_sub(1));
            let count = if pair { 2 } else { 1 };
            self.single_only |= pair;
            fetch(block, &mut buffer.sectors[..count]).await?;
            if pair {
                self.single_only = false;
                buffer.cached = true;
            }
        }
        if audio {
            buffer.next = block.checked_add(1);
        }

        // Only requested sectors enter the medium fingerprint. A seek
        // or a different physical address discards the extra sector.
        let sector = &buffer.sectors[usize::from(hit)];
        self.medium.record(block, sector);
        self.pending = None;
        exchange.reply.signal(*sector);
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
    extern crate alloc;
    use alloc::{sync::Arc, task::Wake};
    use core::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Wakes(AtomicUsize);

    impl Wake for Wakes {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn only_audio_coalesces_packet_wakes_and_returns_the_original_error() {
        let wakes = Arc::new(Wakes::default());
        let waker = Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);
        let mut read = core::pin::pin!(async {
            for _ in 0..16 {
                embassy_futures::yield_now().await;
            }
            Err::<(), _>(42)
        });
        assert!(poll_read(read.as_mut(), &mut cx, false, || unreachable!()).is_pending());
        assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
        assert_eq!(
            poll_read(read.as_mut(), &mut cx, true, || 0),
            Poll::Ready(Err(42))
        );
        assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn stalled_reads_yield_and_reschedule_even_on_timer_wrap_or_a_frozen_clock() {
        let wakes = Arc::new(Wakes::default());
        let waker = Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);
        let polls = Cell::new(0);
        let mut read = core::pin::pin!(core::future::poll_fn(|_| {
            polls.set(polls.get() + 1);
            Poll::<()>::Pending
        }));
        let clock = || {
            u32::MAX
                .wrapping_add(u32::try_from(polls.get()).expect("bounded polls") * (READ_TICKS / 2))
        };
        assert!(poll_read(read.as_mut(), &mut cx, true, clock).is_pending());
        assert_eq!(polls.get(), 2);
        assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
        assert!(poll_read(read.as_mut(), &mut cx, true, || 0).is_pending());
        assert_eq!(polls.get(), 2 + POLL_LIMIT);
        assert_eq!(wakes.0.load(Ordering::Relaxed), 2);
    }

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

    async fn read_sectors<D: BlockDevice>(
        drive: &mut D,
        block: u32,
        sectors: &mut [Sector],
    ) -> Result<(), D::Error> {
        for (lba, sector) in (block..).zip(sectors) {
            drive.read_block(lba, sector).await?;
        }
        Ok(())
    }

    #[test]
    fn sequential_audio_pairs_reads_but_seeks_and_ejected_ports_discard_lookahead() {
        let exchange = Exchange::default();
        let mut server = Server {
            blocks: Some(100),
            ..Server::default()
        };
        let mut buffer = ReadBuffer::new();
        let mut reads = Vec::new();
        exchange.action.set("AUDIO");
        // One single and eight pairs cover 17 consecutive sectors.
        // Leave 38 cached, jump to 67, then approach the disk boundary.
        for block in (20..37).chain([37, 67, 68, 69, 98, 99]) {
            exchange.request.signal(block);
            block_on(server.transfer(&exchange, &mut buffer, async |lba, dst| {
                reads.push((lba, dst.len()));
                for (value, sector) in (lba..).zip(dst) {
                    sector.fill(u8::try_from(value).expect("small disk"));
                }
                Ok::<_, ()>(())
            }))
            .expect("read audio");
            assert_eq!(
                exchange.reply.try_take(),
                Some([u8::try_from(block).expect("small disk"); BLOCK_SIZE])
            );
            if block == 36 {
                assert_eq!(reads.len(), 9);
            }
            if block == 68 {
                buffer = ReadBuffer::new();
            }
        }
        assert_eq!(
            &reads[9..],
            &[(37, 2), (67, 1), (68, 2), (69, 1), (98, 1), (99, 1)]
        );
    }

    #[test]
    fn failed_pair_replays_only_the_requested_sector() {
        let exchange = Exchange::default();
        let mut server = Server {
            blocks: Some(100),
            ..Server::default()
        };
        exchange.action.set("AUDIO");
        let mut buffer = ReadBuffer::new();
        buffer.next = Some(41);
        exchange.request.signal(41);
        assert!(
            block_on(server.transfer(&exchange, &mut buffer, async |lba, dst| {
                assert_eq!((lba, dst.len()), (41, 2));
                dst[0].fill(0xa5);
                Err(())
            }))
            .is_err()
        );
        assert!(exchange.reply.try_take().is_none());
        let mut fresh = ReadBuffer::new();
        for block in [41, 42, 43] {
            if block != 41 {
                exchange.request.signal(block);
            }
            block_on(server.transfer(&exchange, &mut fresh, async |lba, dst| {
                assert_eq!((lba, dst.len()), (block, 1));
                dst[0].fill(17);
                Ok::<_, ()>(())
            }))
            .expect("single-sector replay");
            assert_eq!(exchange.reply.try_take(), Some([17; BLOCK_SIZE]));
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
            let mut buffer = ReadBuffer::new();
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
                            .transfer(&exchange, &mut buffer, async |lba, dst| read_sectors(
                                &mut Interrupted(false),
                                lba,
                                dst
                            )
                            .await)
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
                    buffer = ReadBuffer::new();
                    assert!(matches!(
                        select(
                            server.transfer(&exchange, &mut buffer, async |lba, dst| read_sectors(
                                &mut hung, lba, dst
                            )
                            .await),
                            core::future::ready(())
                        )
                        .await,
                        Either::Second(())
                    ));
                    assert_eq!(buffer.sectors[0], [0xa5; BLOCK_SIZE]);
                    buffer = ReadBuffer::new();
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
                    .transfer(&exchange, &mut buffer, async |lba, dst| {
                        read_sectors(&mut drive, lba, dst).await
                    })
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
