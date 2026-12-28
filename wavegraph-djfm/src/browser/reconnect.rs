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
    cell::{Cell, RefCell},
    convert::Infallible,
    pin::Pin,
    task::{Context, Poll, Waker},
};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, signal::Signal};
use fm1_fat32::{BLOCK_SIZE, BlockDevice};

type Sector = [u8; BLOCK_SIZE];
type Slot<T> = Signal<NoopRawMutex, T>;

// At 24 MHz, 6,000 timer ticks are 250 us, under a tenth of a
// 128-frame audio block. A single poll can run past this soft limit.
const READ_TICKS: u32 = fm1::time::Timers::CRYSTAL_HZ / 4_000;
// Fast status polls should usually run to the time limit. Retain a
// finite count as a backstop if the hardware clock stops advancing.
const POLL_LIMIT: usize = 256;

/// Poll one physical READ without unwinding the entire storage task for
/// every USB packet. The FM-1 bulk driver checks the controller and wakes
/// itself while waiting. A four-sector read has 32 data packets of 64 bytes.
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

/// Keep the sector in a fixed slot. Moving an entire sector in and out
/// of Signal's state costs extra copies and a 512-byte poll temporary
/// on pi32v2. The client can only request another sector after copying
/// this one, and neither borrow crosses a wake or an await.
struct Reply {
    ready: Slot<()>,
    data: RefCell<Sector>,
}

impl Default for Reply {
    fn default() -> Self {
        Self {
            ready: Slot::new(),
            data: RefCell::new([0; BLOCK_SIZE]),
        }
    }
}

impl Reply {
    fn publish(&self, sector: &Sector) {
        self.data.borrow_mut().copy_from_slice(sector);
        self.ready.signal(());
    }

    async fn receive(&self, dst: &mut Sector) {
        self.ready.wait().await;
        dst.copy_from_slice(&*self.data.borrow());
    }

    #[cfg(test)]
    fn try_take(&self) -> Option<Sector> {
        self.ready.try_take().map(|()| *self.data.borrow())
    }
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
    audio_posted: Cell<bool>,
    reply: Reply,
}

impl Exchange {
    /// The port runs first in select. When FAT posts another audio sector
    /// later in the same poll, let the port serve it immediately. A cached
    /// four-sector run can take just one trip through the executor.
    ///
    /// Retry only a fresh handoff. An outstanding physical READ, a drive
    /// in recovery, and a decoder yield must each return to the executor.
    /// Check the same soft time budget as poll_read between handoffs.
    pub fn poll_audio<F: Future>(
        &self,
        mut session: Pin<&mut F>,
        cx: &mut Context<'_>,
        mut cycles: impl FnMut() -> u32,
    ) -> Poll<F::Output> {
        let start = cycles();
        for turn in 0..=RUN {
            self.audio_posted.set(false);
            let result = session.as_mut().poll(cx);
            if result.is_ready() || !self.audio_posted.get() {
                return result;
            }
            if turn == RUN || cycles().wrapping_sub(start) >= READ_TICKS {
                break;
            }
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }

    /// A decoder turn inside a directory or ANLZ scan still gets
    /// audio batching. Restore the caller's label on either result.
    /// Cancelling the enclosing session always retires the exchange.
    pub async fn audio<T>(&self, turn: impl Future<Output = T>) -> T {
        let outer = self.action.replace("AUDIO");
        let value = turn.await;
        self.action.set(outer);
        value
    }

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
        self.exchange
            .audio_posted
            .set(self.exchange.action.get() == "AUDIO");
        self.exchange.request.signal(block);
        self.exchange.reply.receive(dst).await;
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
    // A failed or cancelled physical read leaves both the request and
    // its kind here until we can replay it on a verified connection.
    in_flight: Option<ReadKind>,
    failed_bursts: u8,
}

enum ReadKind {
    Single,
    Burst,
}

// Give transient faults two chances to clear. A drive that repeatedly
// rejects multi-sector reads should stop paying the reconnect penalty.
const BURST_LIMIT: u8 = 3;

// Two files can cross cluster boundaries in different FAT sectors.
// Keep both isolated lookups without evicting either audio run.
const RUN: usize = 4;
const SLOTS: usize = 2 + 2 * RUN;

/// This belongs to one physical connection. Reattachment always starts
/// with empty tags, including when reusing the same logical mount.
pub(super) struct ReadBuffer {
    pub sectors: [Sector; SLOTS],
    singles: [Option<u32>; 2],
    replace: usize,
    promote: Option<u32>,
    runs: [core::ops::Range<u32>; 2],
    victim: usize,
}

impl ReadBuffer {
    pub const fn new() -> Self {
        Self {
            sectors: [[0; BLOCK_SIZE]; SLOTS],
            singles: [None; 2],
            replace: 0,
            promote: None,
            runs: [0..0, 0..0],
            victim: 0,
        }
    }

    fn forget(&mut self) {
        self.singles = [None; 2];
        self.replace = 0;
        self.promote = None;
        self.runs = [0..0, 0..0];
        self.victim = 0;
    }

    fn hit(&mut self, block: u32) -> Option<usize> {
        if let Some(i) = self.singles.iter().position(|&tag| tag == Some(block)) {
            self.replace = i ^ 1;
            return Some(i);
        }
        let i = self.runs.iter().position(|r| r.contains(&block))?;
        self.promote = None;
        self.victim = i ^ 1;
        let offset =
            usize::try_from(block.wrapping_sub(self.runs[i].start)).expect("sector offset");
        Some(Self::base(i).saturating_add(offset))
    }

    fn continuation(&mut self, block: u32) -> Option<usize> {
        // FAT lookups bypass this check, even on a miss. They can
        // separate every pair of audio sectors on small clusters.
        let sequential = self.promote.take() == Some(block);
        self.runs
            .iter()
            .position(|r| !r.is_empty() && r.end == block)
            .or(sequential.then_some(self.victim))
    }

    fn base(i: usize) -> usize {
        if i == 0 { 2 } else { 2 + RUN }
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
    /// sequential, share command and status overhead across up to
    /// four sectors. Never assume the next FAT cluster is contiguous.
    pub async fn transfer<E>(
        &mut self,
        exchange: &Exchange,
        buffer: &mut ReadBuffer,
        mut fetch: impl AsyncFnMut(u32, &mut [Sector]) -> Result<(), E>,
    ) -> Result<(), E> {
        let block = self.requested(exchange).await;
        let audio = exchange.action.get() == "AUDIO";
        // A timeout can drop the fetch future before it returns an
        // error. Count the interrupted burst once on reentry. Forget
        // every tag so the pending sector always gets a physical read.
        if let Some(ReadKind::Burst) = self.in_flight {
            self.failed_bursts = self.failed_bursts.saturating_add(1);
        }
        if !audio || self.in_flight.is_some() {
            buffer.forget();
        }
        let batch = audio && self.failed_bursts < BURST_LIMIT && self.medium.may_prefetch(block);
        let slot = if let Some(hit) = buffer.hit(block) {
            hit
        } else if batch
            && let Some(i) = buffer.continuation(block)
            && let Some(blocks) = self.blocks
            && block < blocks
        {
            // Stop at the next four-sector boundary to limit speculation
            // on fragmented disks. Also clip the last group to the device.
            let width = u32::try_from(RUN).expect("small run");
            let offset = block.checked_rem(width).expect("nonzero run");
            let count = width
                .saturating_sub(offset)
                .min(blocks.saturating_sub(block));
            let start = ReadBuffer::base(i);
            let len = usize::try_from(count).expect("small run");
            buffer.runs[i] = 0..0;
            // A run clipped to one sector has no speculative reads.
            self.in_flight = Some(if count > 1 {
                ReadKind::Burst
            } else {
                ReadKind::Single
            });
            fetch(block, &mut buffer.sectors[start..][..len]).await?;
            buffer.runs[i] = block..block.saturating_add(count);
            buffer.victim = i ^ 1;
            start
        } else {
            let i = buffer.replace;
            buffer.singles[i] = None;
            self.in_flight = Some(ReadKind::Single);
            fetch(block, core::slice::from_mut(&mut buffer.sectors[i])).await?;
            if audio {
                buffer.singles[i] = Some(block);
                buffer.replace = i ^ 1;
                if batch {
                    buffer.promote = block.checked_add(1);
                }
            }
            i
        };
        self.in_flight = None;
        // Fingerprint exactly the requested bytes, even for a cache hit.
        let sector = &buffer.sectors[slot];
        self.medium.record(block, sector);
        self.pending = None;
        exchange.reply.publish(sector);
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
    fn cached_audio_handoffs_finish_a_run_before_yielding() {
        let exchange = Exchange::default();
        exchange.action.set("AUDIO");
        let mut disk = Disk {
            exchange: &exchange,
            blocks: 100,
        };
        let mut server = Server {
            blocks: Some(100),
            ..Server::default()
        };
        let mut buffer = ReadBuffer::new();
        buffer.runs[0] = 32..36;
        let start = ReadBuffer::base(0);
        for (i, sector) in buffer.sectors[start..][..RUN].iter_mut().enumerate() {
            sector.fill(u8::try_from(32 + i).expect("cached sector"));
        }
        let service = async {
            for _ in 0..=RUN {
                server
                    .transfer(&exchange, &mut buffer, async |_, _| Err(()))
                    .await
                    .expect("cache hit attempted physical I/O");
            }
        };
        let client = async {
            let mut sector = [0; BLOCK_SIZE];
            for block in 32_u8..36 {
                disk.read_block(u32::from(block), &mut sector)
                    .await
                    .expect("logical disk");
                assert_eq!(sector, [block; BLOCK_SIZE]);
            }
        };
        let mut session = core::pin::pin!(select(service, client));
        let mut cx = Context::from_waker(Waker::noop());
        let result = exchange.poll_audio(session.as_mut(), &mut cx, || 0);
        assert!(matches!(result, Poll::Ready(Either::Second(()))));
    }

    #[test]
    fn only_new_audio_requests_repeat_within_the_session_budget() {
        let exchange = Exchange::default();
        let wakes = Arc::new(Wakes::default());
        let waker = Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);
        let polls = Cell::new(0);
        let mut session = core::pin::pin!(core::future::poll_fn(|_| {
            polls.set(polls.get() + 1);
            exchange.audio_posted.set(exchange.action.get() == "AUDIO");
            Poll::<()>::Pending
        }));
        exchange.action.set("LIST");
        let result = exchange.poll_audio(session.as_mut(), &mut cx, || 0);
        assert!(result.is_pending());
        assert_eq!(polls.get(), 1);
        exchange.action.set("AUDIO");
        let clock = || match polls.get() {
            1 => u32::MAX,
            _ => READ_TICKS,
        };
        let result = exchange.poll_audio(session.as_mut(), &mut cx, clock);
        assert!(result.is_pending());
        assert_eq!(polls.get(), 2);
        let result = exchange.poll_audio(session.as_mut(), &mut cx, || 0);
        assert!(result.is_pending());
        assert_eq!(polls.get(), 3 + RUN);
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
    fn nested_decoder_turn_restores_the_browser_even_on_error() {
        let exchange = Exchange::default();
        exchange.action.set("ANLZ");
        let result = block_on(exchange.audio(async {
            embassy_futures::yield_now().await;
            assert_eq!(exchange.action.get(), "AUDIO");
            Err::<(), _>(42)
        }));
        assert_eq!(result, Err(42));
        assert_eq!(exchange.action.get(), "ANLZ");
    }

    #[test]
    fn two_runs_survive_overlapping_pcm_tails_and_distinct_fat_lookups() {
        let exchange = Exchange::default();
        let mut server = Server {
            blocks: Some(100),
            ..Server::default()
        };
        let mut buffer = ReadBuffer::new();
        let mut reads = Vec::new();
        exchange.action.set("AUDIO");
        let image = fat32_image(false, &[]);
        server.medium.record(0, image.first_chunk().expect("boot"));
        // A cold FAT lookup at 32 must preserve the sequence 51, 52.
        // Adjacent FAT misses at 36 and 37 must leave both runs intact
        // for the overlapping tail of each deck's next PCM packet.
        for block in [
            51, 32, 52, 53, 67, 68, 36, 37, 53, 54, 37, 68, 69, 36, 55, 56, 57, 37, 70, 71, 72, 58,
        ] {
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
        }
        assert_eq!(
            reads,
            [
                (51, 1),
                (32, 1),
                (52, 4),
                (67, 1),
                (68, 4),
                (36, 1),
                (37, 1),
                (56, 4),
                (72, 4)
            ]
        );
    }

    #[test]
    fn two_unaligned_pcm_streams_keep_bursting_across_fat_lookups() {
        // Model the byte ranges the player reads after a 54-byte AIFF
        // header. Each turn covers 1,152 packed 24-bit stereo frames.
        // The fixture has one sector per cluster, so a FAT lookup falls
        // between every pair of data sectors. Each file spans 136 sectors.
        const PACKET: usize = 1152 * 6;
        let a: Vec<u8> = (0..136_u8).flat_map(|n| [n; BLOCK_SIZE]).collect();
        let b: Vec<u8> = a.iter().map(|&n| !n).collect();
        let files = [("A       AIF", &a), ("B       AIF", &b)].map(|(short, data)| FileSpec {
            short,
            name: "",
            long: false,
            data,
        });
        let mut drive = RamCard::new(fat32_image(true, &files));
        let exchange = Exchange::default();
        let mut commands = 0_usize;
        let client = async {
            let mut volume = Volume::mount(exchange.open().await).await.expect("mount");
            let mut cursors = [
                volume.open_file("A.AIF").await.expect("A"),
                volume.open_file("B.AIF").await.expect("B"),
            ];
            for cursor in &mut cursors {
                volume.seek(cursor, 54).await.expect("audio offset");
            }
            exchange.action.set("AUDIO");
            let mut packet = [0; PACKET];
            let mut pos = 54_usize;
            for _ in 0..10 {
                let end = pos.checked_add(PACKET).expect("fixture");
                for (i, cursor) in cursors.iter_mut().enumerate() {
                    let n = volume.read_file(cursor, &mut packet).await.expect("read");
                    assert_eq!(n, PACKET);
                    assert_eq!(&packet[..], &files[i].data[pos..end]);
                }
                pos = end;
            }
        };
        let service = async {
            let mut server = Server::default();
            let mut buffer = ReadBuffer::new();
            server
                .attach(&exchange, &mut drive, &mut buffer.sectors[0])
                .await
                .expect("attach");
            loop {
                server
                    .transfer(&exchange, &mut buffer, async |lba, dst| {
                        if exchange.action.get() == "AUDIO" {
                            commands = commands.saturating_add(1);
                        }
                        read_sectors(&mut drive, lba, dst).await
                    })
                    .await
                    .expect("transfer");
            }
        };
        assert!(matches!(
            block_on(select(client, service)),
            Either::First(())
        ));
        // Allow five physical commands per turn on average, including
        // cold misses and transitions to a new FAT sector.
        assert!((1..=100).contains(&commands), "{commands} physical reads");
    }

    #[test]
    fn read_ahead_stops_at_capacity_and_does_not_cross_sessions() {
        let exchange = Exchange::default();
        let mut server = Server {
            blocks: Some(u32::MAX),
            ..Server::default()
        };
        let mut buffer = ReadBuffer::new();
        let mut reads = Vec::new();
        let end = u32::MAX;
        for (action, block) in [
            ("AUDIO", end - 4),
            ("AUDIO", end - 3),
            ("AUDIO", end - 1),
            ("LIST", end - 2),
            ("AUDIO", end - 1),
            ("AUDIO", 7),
            ("AUDIO", 8),
            ("AUDIO", 9),
        ] {
            exchange.action.set(action);
            exchange.request.signal(block);
            block_on(server.transfer(&exchange, &mut buffer, async |lba, dst| {
                reads.push((lba, dst.len()));
                dst.fill([42; BLOCK_SIZE]);
                Ok::<_, ()>(())
            }))
            .expect("read");
            assert_eq!(exchange.reply.try_take(), Some([42; BLOCK_SIZE]));
            if block == 8 {
                buffer.forget();
            }
        }
        assert_eq!(
            reads,
            [
                (end - 4, 1),
                (end - 3, 3),
                (end - 2, 1),
                (end - 1, 1),
                (7, 1),
                (8, 4),
                (9, 1),
            ]
        );
    }

    #[test]
    fn cancelled_burst_replays_the_pending_sector_before_any_cache_hit() {
        let exchange = Exchange::default();
        let mut server = Server {
            blocks: Some(100),
            ..Server::default()
        };
        let mut buffer = ReadBuffer::new();
        exchange.action.set("AUDIO");
        buffer.runs = [36..40, 80..84];
        exchange.request.signal(40);

        // Drop a burst after the device has touched the buffer. Neither
        // the partial response nor the other deck's old run is reusable.
        let result = block_on(select(
            server.transfer(&exchange, &mut buffer, async |block, dst| {
                assert_eq!((block, dst.len()), (40, 4));
                dst[0].fill(0xa5);
                core::future::pending::<Result<(), ()>>().await
            }),
            core::future::ready(()),
        ));
        assert!(matches!(result, Either::Second(())));
        assert_eq!(server.pending, Some(40));
        assert!(exchange.reply.try_take().is_none());

        for (sector, count) in [(40, 1), (81, 1), (82, 2)] {
            if sector != 40 {
                exchange.request.signal(sector);
            }
            block_on(server.transfer(&exchange, &mut buffer, async |block, dst| {
                assert_eq!((block, dst.len()), (sector, count));
                dst.fill([42; BLOCK_SIZE]);
                Ok::<_, ()>(())
            }))
            .expect("replay");
            assert_eq!(exchange.reply.try_take(), Some([42; BLOCK_SIZE]));
        }
    }

    #[test]
    fn failed_bursts_resume_twice_then_use_singles_for_this_mount() {
        let exchange = Exchange::default();
        let mut server = Server {
            blocks: Some(100),
            ..Server::default()
        };
        exchange.action.set("AUDIO");
        let mut buffer = ReadBuffer::new();
        buffer.promote = Some(40);
        let mut reads = Vec::new();

        // After each interrupted burst, fail its first single-sector
        // replay too. These retries must never count as burst failures.
        for block in [40, 41, 44, 45, 48, 49, 50, 49, 50, 51, 52] {
            exchange.request.signal(block);
            if matches!(block, 40 | 44 | 48) {
                for count in [4, 1] {
                    let read = server.transfer(&exchange, &mut buffer, async |lba, dst| {
                        assert_eq!((lba, dst.len()), (block, count));
                        dst[0].fill(0xa5);
                        Err(())
                    });
                    assert!(block_on(read).is_err());
                    assert_eq!(server.pending, Some(block));
                    assert!(exchange.reply.try_take().is_none());
                    buffer = ReadBuffer::new();
                }
            }
            block_on(server.transfer(&exchange, &mut buffer, async |lba, dst| {
                reads.push((lba, dst.len()));
                dst.fill([17; BLOCK_SIZE]);
                Ok::<_, ()>(())
            }))
            .expect("read");
            assert_eq!(exchange.reply.try_take(), Some([17; BLOCK_SIZE]));
        }
        // Each replay stands alone. After the third failed burst, even
        // 52 is a single, but repeated requests for 49 and 50 still hit.
        assert_eq!(
            reads,
            [
                (40, 1),
                (41, 3),
                (44, 1),
                (45, 3),
                (48, 1),
                (49, 1),
                (50, 1),
                (51, 1),
                (52, 1),
            ]
        );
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
