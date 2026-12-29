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

use super::{READ_SECTORS as RUN, medium::Medium};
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
// Keep the executor's bound on fresh cache handoffs independent of
// the size of the storage command being tested.
const HANDOFF_LIMIT: usize = 4;

/// Coalesce self-wakes from polled USB packets within one audio READ.
/// The command and status wrappers poll in both builds. In IRQ mode
/// only the data batches can sleep waiting for a hardware wake.
///
/// Coalesce those wakes only inside the audio transfer. On either limit
/// we schedule the real task unconditionally, so even a stalled clock or
/// a lost inner wake cannot strand the transfer. The outer task still owns
/// timeouts and reconnection. Panel and DAC interrupts remain enabled.
///
/// A batch can finish while the no-op waker is installed. If that happens
/// before the snapshot, the local loop or its bounded wake makes progress.
/// If the snapshot says armed, the real poll sees completion or installs
/// the task waker. Never sleep based on the snapshot alone.
#[inline(never)]
pub(super) fn poll_read<F: Future>(
    mut read: Pin<&mut F>,
    cx: &mut Context<'_>,
    audio: bool,
    mut armed: impl FnMut() -> bool,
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
        if armed() {
            // This poll also observes a batch that has just completed.
            return read.poll(cx);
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
    #[cfg(feature = "usb-queue")]
    pub closing: Cell<bool>,
    #[cfg(feature = "usb-queue")]
    pub pcm: Cell<Option<crate::stream::PcmDemand>>,
    #[cfg(feature = "usb-queue")]
    pub pair_active: Cell<bool>,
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
    /// later in the same poll, let the port serve it immediately. Allow
    /// one cached run for a known PCM packet, otherwise four handoffs.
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
        #[cfg(feature = "usb-queue")]
        const MAX: usize = RUN;
        #[cfg(not(feature = "usb-queue"))]
        const MAX: usize = HANDOFF_LIMIT;
        for turn in 0..=MAX {
            self.audio_posted.set(false);
            let result = session.as_mut().poll(cx);
            if result.is_ready() || !self.audio_posted.get() {
                return result;
            }
            let limit = HANDOFF_LIMIT;
            #[cfg(feature = "usb-queue")]
            let limit = if self.pcm.get().is_some() { RUN } else { limit };
            if turn >= limit || cycles().wrapping_sub(start) >= READ_TICKS {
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
const SLOTS: usize = if cfg!(feature = "usb-queue") {
    2
} else {
    2 + 2 * RUN
};

#[cfg(feature = "usb-queue")]
pub(super) struct Ahead {
    pub block: u32,
    pub victim: usize,
    pub next: Option<u32>,
}

/// This belongs to one physical connection. Reattachment always starts
/// with empty tags, including when reusing the same logical mount.
pub(super) struct ReadBuffer {
    pub sectors: [Sector; SLOTS],
    #[cfg(feature = "usb-queue")]
    pub pages: [fm1::usb_host::CachePage; 2],
    singles: [Option<u32>; 2],
    replace: usize,
    promote: Option<u32>,
    runs: [core::ops::Range<u32>; 2],
    victim: usize,
}

impl ReadBuffer {
    #[cfg(any(not(feature = "usb-queue"), test))]
    pub fn new() -> Self {
        #[cfg(feature = "usb-queue")]
        {
            extern crate alloc;
            use alloc::boxed::Box;
            Self::from_pages(Box::leak(Box::new([[[0; BLOCK_SIZE]; RUN]; 2])))
        }
        #[cfg(not(feature = "usb-queue"))]
        Self::empty()
    }

    #[cfg(feature = "usb-queue")]
    pub fn from_pages(pages: &'static mut [[Sector; RUN]; 2]) -> Self {
        Self::empty(pages.each_mut().map(fm1::usb_host::CachePage::new))
    }

    fn empty(#[cfg(feature = "usb-queue")] pages: [fm1::usb_host::CachePage; 2]) -> Self {
        Self {
            #[cfg(feature = "usb-queue")]
            pages,
            sectors: [[0; BLOCK_SIZE]; SLOTS],
            singles: [None; 2],
            replace: 0,
            promote: None,
            runs: [0..0, 0..0],
            victim: 0,
        }
    }

    fn run(&mut self, i: usize) -> &mut [Sector] {
        #[cfg(feature = "usb-queue")]
        {
            self.pages[i].storage().expect("completed cache loan")
        }
        #[cfg(not(feature = "usb-queue"))]
        {
            &mut self.sectors[Self::base(i)..][..RUN]
        }
    }

    fn sector(&mut self, slot: usize) -> &Sector {
        #[cfg(feature = "usb-queue")]
        if slot >= 2 {
            let n = slot.wrapping_sub(2);
            return &self.run(n / RUN)[n % RUN];
        }
        &self.sectors[slot]
    }

    pub fn forget(&mut self) {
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
    pub(super) fn singles_only(&self) -> bool {
        self.failed_bursts >= BURST_LIMIT
    }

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

    // Keep an exact hit on the previous successor eligible even if this
    // request has no packet hint. Only scheduling a new pair needs one.
    #[cfg(feature = "usb-queue")]
    pub fn ahead(&self, exchange: &Exchange, buffer: &ReadBuffer) -> Option<Ahead> {
        let block = self.pending?;
        let blocks = self.blocks?;
        if exchange.action.get() != "AUDIO"
            || self.in_flight.is_some()
            || self.singles_only()
            || !block.is_multiple_of(8)
            || block.checked_add(8)? > blocks
            || !self.medium.may_prefetch(block)
            || buffer.singles.contains(&Some(block))
            || buffer.runs.iter().any(|r| r.contains(&block))
        {
            return None;
        }
        let victim = buffer
            .runs
            .iter()
            .position(|r| !r.is_empty() && r.end == block)?;
        let next = (block.checked_add(16).is_some_and(|end| end <= blocks)
            && self.medium.may_pair(block, exchange.pcm.get())
            && !buffer
                .runs
                .iter()
                .any(|r| r.contains(&block.saturating_add(8))))
        .then(|| block.saturating_add(8));
        Some(Ahead {
            block,
            victim,
            next,
        })
    }

    #[cfg(feature = "usb-queue")]
    pub fn begin_pair(&mut self, buffer: &mut ReadBuffer, plan: &Ahead) {
        buffer.runs[plan.victim] = 0..0;
        buffer.promote = None;
        self.in_flight = Some(ReadKind::Burst);
    }

    #[cfg(feature = "usb-queue")]
    pub fn publish_first(&mut self, exchange: &Exchange, block: u32, sector: &Sector) {
        // Keep Burst until both commands complete so a failed successor
        // counts once on reentry. The demand has already been satisfied.
        self.medium.record(block, sector);
        self.pending = None;
        exchange.reply.publish(sector);
    }

    #[cfg(feature = "usb-queue")]
    pub fn install(&mut self, buffer: &mut ReadBuffer, plan: &Ahead) {
        buffer.runs[plan.victim] = plan.block..plan.block.saturating_add(8);
        buffer.victim = plan.victim ^ 1;
        buffer.promote = None;
        self.in_flight = None;
    }

    // At a fragmented cluster switch there may be no physical continuation.
    // A PCM body read still benefits from a burst. Use the deck's preferred
    // cache page only after FAT requests a real sector and the volume
    // confirms room for a whole run. Do not speculate during recovery.
    fn burst_page(
        &self,
        buffer: &mut ReadBuffer,
        block: u32,
        #[cfg(feature = "usb-queue")] exchange: &Exchange,
    ) -> Option<usize> {
        let page = buffer.continuation(block);
        #[cfg(feature = "usb-queue")]
        if page.is_none()
            && self.in_flight.is_none()
            && let Some(pcm) = exchange.pcm.get()
            && self.medium.same_cluster(block, 8)
        {
            return Some(usize::from(pcm.second));
        }
        page
    }

    /// FAT still requests one sector at a time. Once audio reads become
    /// sequential, share command and status overhead across one run.
    /// Never assume the next FAT cluster is contiguous.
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
        let batch = audio && !self.singles_only() && self.medium.may_prefetch(block);
        let slot = if let Some(hit) = buffer.hit(block) {
            hit
        } else if batch
            && let Some(i) = self.burst_page(
                buffer,
                block,
                #[cfg(feature = "usb-queue")]
                exchange,
            )
            && let Some(blocks) = self.blocks
            && block < blocks
        {
            // Stop at the next run boundary to limit speculation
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
            fetch(block, &mut buffer.run(i)[..len]).await?;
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
        let sector = buffer.sector(slot);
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
        assert!(
            poll_read(
                read.as_mut(),
                &mut cx,
                false,
                || unreachable!(),
                || unreachable!()
            )
            .is_pending()
        );
        assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
        assert_eq!(
            poll_read(read.as_mut(), &mut cx, true, || false, || 0),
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
        assert!(poll_read(read.as_mut(), &mut cx, true, || false, clock).is_pending());
        assert_eq!(polls.get(), 2);
        assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
        assert!(poll_read(read.as_mut(), &mut cx, true, || false, || 0).is_pending());
        assert_eq!(polls.get(), 2 + POLL_LIMIT);
        assert_eq!(wakes.0.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn an_interrupt_owned_batch_sleeps_on_the_real_waker() {
        let wakes = Arc::new(Wakes::default());
        let waker = Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);
        let polls = Cell::new(0);
        let real = Cell::new(false);
        let mut read = core::pin::pin!(core::future::poll_fn(|cx| {
            polls.set(polls.get() + 1);
            real.set(cx.waker().will_wake(&waker));
            Poll::<()>::Pending
        }));
        // Two polls of the command wrapper, then USB0 takes the data.
        let armed = || polls.get() >= 3;
        assert!(poll_read(read.as_mut(), &mut cx, true, armed, || 0).is_pending());
        assert_eq!(polls.get(), 4);
        assert!(real.get());
        assert_eq!(wakes.0.load(Ordering::Relaxed), 0, "no self-wake");
    }

    #[test]
    fn a_completion_racing_the_armed_check_cannot_strand_an_audio_read() {
        // The last packet woke only the local no-op waker. If we
        // sampled Armed just before it arrived, repoll with the task
        // waker. If we sampled Done, exercise both budget outcomes.
        for (saw_armed, expired) in [(true, true), (false, true), (false, false)] {
            let wakes = Arc::new(Wakes::default());
            let waker = Waker::from(wakes.clone());
            let mut cx = Context::from_waker(&waker);
            let done = Cell::new(false);
            let waiter = Cell::new(None);
            let mut read = core::pin::pin!(core::future::poll_fn(|cx| {
                if done.get() {
                    assert_eq!(cx.waker().will_wake(&waker), saw_armed);
                    return Poll::Ready(42);
                }
                waiter.set(Some(cx.waker().clone()));
                Poll::Pending
            }));
            let interrupt = || {
                assert!(!done.replace(true));
                waiter.take().expect("registered").wake();
                saw_armed
            };
            let clock = || if done.get() && expired { READ_TICKS } else { 0 };
            let mut result = poll_read(read.as_mut(), &mut cx, true, interrupt, clock);
            if expired && !saw_armed {
                assert!(result.is_pending());
                assert_eq!(wakes.0.swap(0, Ordering::Relaxed), 1);
                result = poll_read(read.as_mut(), &mut cx, true, || unreachable!(), clock);
            }
            assert_eq!(result, Poll::Ready(42));
            assert_eq!(wakes.0.load(Ordering::Relaxed), 0);
        }
    }

    #[test]
    fn four_cached_audio_handoffs_finish_before_yielding() {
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
        for (i, sector) in buffer.run(0).iter_mut().enumerate() {
            sector.fill(u8::try_from(32 + i).expect("cached sector"));
        }
        let service = async {
            for _ in 0..=HANDOFF_LIMIT {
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
        assert_eq!(polls.get(), 3 + 4, "four fresh handoffs at either width");
        assert_eq!(wakes.0.load(Ordering::Relaxed), 2);
        #[cfg(feature = "usb-queue")]
        {
            exchange
                .pcm
                .set(crate::stream::PcmDemand::new(54, 4608, false));
            let before = polls.get();
            assert!(
                exchange
                    .poll_audio(session.as_mut(), &mut cx, || 0)
                    .is_pending()
            );
            assert_eq!(polls.get() - before, 1 + RUN);
            let before = polls.get();
            let clock = || {
                if polls.get() == before {
                    u32::MAX
                } else {
                    READ_TICKS
                }
            };
            assert!(
                exchange
                    .poll_audio(session.as_mut(), &mut cx, clock)
                    .is_pending()
            );
            assert_eq!(polls.get() - before, 1);
            assert_eq!(wakes.0.load(Ordering::Relaxed), 4);
        }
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
                (56, RUN),
                (72, RUN)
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
                (8, RUN),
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
                assert_eq!((block, dst.len()), (40, RUN));
                dst[0].fill(0xa5);
                core::future::pending::<Result<(), ()>>().await
            }),
            core::future::ready(()),
        ));
        assert!(matches!(result, Either::Second(())));
        assert_eq!(server.pending, Some(40));
        assert!(exchange.reply.try_take().is_none());

        for (sector, count) in [(40, 1), (81, 1), (82, RUN - 2)] {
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
        let width = u32::try_from(RUN).expect("small run");
        let a = 40;
        let b = a + width;
        let c = b + width;
        for block in [
            a,
            a + 1,
            b,
            b + 1,
            c,
            c + 1,
            c + 2,
            c + 1,
            c + 2,
            c + 3,
            c + width,
        ] {
            exchange.request.signal(block);
            if [a, b, c].contains(&block) {
                assert!(!server.singles_only());
                for count in [RUN, 1] {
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
        // the next aligned read is a single. Both isolated slots still hit.
        assert!(server.singles_only());
        assert!(!Server::default().singles_only());
        assert_eq!(
            reads,
            [
                (a, 1),
                (a + 1, RUN - 1),
                (b, 1),
                (b + 1, RUN - 1),
                (c, 1),
                (c + 1, 1),
                (c + 2, 1),
                (c + 3, 1),
                (c + width, 1),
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

#[cfg(all(test, feature = "usb-queue"))]
mod queue_tests {
    use super::*;
    use embassy_futures::block_on;

    fn mounted(cluster: u8) -> (Server, Exchange, ReadBuffer) {
        let mut s = Server {
            blocks: Some(512),
            pending: Some(72),
            ..Server::default()
        };
        let x = Exchange::default();
        x.action.set("AUDIO");
        // The cached run ends at sector 72. This packet begins there
        // and needs a ninth sector at 80 in the same 32-sector cluster.
        x.pcm
            .set(crate::stream::PcmDemand::new(8 * 512, 4608, false));
        let mut boot = [0; 512];
        boot[11..13].copy_from_slice(&512u16.to_le_bytes());
        boot[13] = cluster;
        boot[14] = 32;
        boot[16] = 1;
        boot[32..36].copy_from_slice(&512u32.to_le_bytes());
        boot[36] = 32;
        boot[44] = 2;
        boot[66] = 0x29;
        boot[67] = 1;
        boot[510..].copy_from_slice(&[0x55, 0xaa]);
        s.medium.record(0, &boot);
        s.medium.record(64, &[1; 512]);
        let mut buf = ReadBuffer::new();
        buf.runs = [64..72, 144..152];
        buf.run(1).fill([0x88; 512]);
        (s, x, buf)
    }

    #[test]
    fn only_a_packet_crossing_the_run_can_queue_a_successor() {
        let (s, x, buf) = mounted(32);
        let plan = || s.ahead(&x, &buf).expect("eligible for a staged hit");
        for second in [false, true] {
            for (bytes, next) in [(4096, None), (4097, Some(80))] {
                x.pcm
                    .set(crate::stream::PcmDemand::new(8 * 512, bytes, second));
                assert_eq!(plan().next, next);
            }
            // A compressed frame or a header follows the PCM turn.
            x.pcm.set(None);
            let p = plan();
            assert_eq!((p.block, p.next, p.victim), (72, None, 0));
        }
    }

    #[test]
    fn queue_requires_actual_continuation_and_a_complete_same_cluster_pair() {
        let (mut s, x, mut buf) = mounted(32);
        let p = s.ahead(&x, &buf).expect("queued plan");
        assert_eq!((p.block, p.next, p.victim), (72, Some(80), 0));
        s.blocks = Some(87);
        assert!(s.ahead(&x, &buf).expect("queued plan").next.is_none());
        s.blocks = Some(79);
        assert!(s.ahead(&x, &buf).is_none());
        s.blocks = Some(512);
        s.pending = Some(u32::MAX - 7);
        assert!(s.ahead(&x, &buf).is_none());
        s.pending = Some(72);
        buf.singles[0] = Some(72);
        assert!(s.ahead(&x, &buf).is_none());
        buf.singles[0] = None;
        x.action.set("FAT");
        assert!(s.ahead(&x, &buf).is_none());
        x.action.set("AUDIO");
        s.failed_bursts = BURST_LIMIT;
        assert!(s.ahead(&x, &buf).is_none());
        s.failed_bursts = 0;
        buf.forget();
        assert!(s.ahead(&x, &buf).is_none());
        let (s, x, buf) = mounted(16);
        assert!(s.ahead(&x, &buf).expect("queued plan").next.is_none());
    }
    #[test]
    fn queued_credit_tracks_demand_not_prediction() {
        let (mut s, x, mut buf) = mounted(32);
        let p = s.ahead(&x, &buf).expect("queued plan");
        assert!(!x.closing.get() && !x.pair_active.get());
        s.begin_pair(&mut buf, &p);
        assert!(buf.runs[0].is_empty() && s.ahead(&x, &buf).is_none());
        assert!(x.reply.try_take().is_none());
        buf.run(0).fill([0xab; 512]);
        s.publish_first(&x, 72, &buf.run(0)[0]);
        assert_eq!(x.reply.try_take(), Some([0xab; 512]));
        assert!(s.pending.is_none() && s.in_flight.is_some());
        s.install(&mut buf, &p);
        assert!(x.reply.try_take().is_none());
        assert!(buf.hit(80).is_none());
        assert_eq!(buf.runs[1], 144..152);
        s.pending = Some(145);
        block_on(s.transfer(&x, &mut buf, async |_, _| Err(()))).expect("cache hit");
        assert_eq!(x.reply.try_take(), Some([0x88; 512]));
        s.pending = Some(80);
        x.pcm.set(None);
        let q = s.ahead(&x, &buf).expect("queued plan");
        assert_eq!(q.next, None);
        buf.run(q.victim).fill([0xcd; 512]);
        s.install(&mut buf, &q);
        block_on(s.transfer(&x, &mut buf, async |_, _| Err(()))).expect("cache hit");
        assert_eq!(x.reply.try_take(), Some([0xcd; 512]));
        assert!(x.reply.try_take().is_none());
    }
}

#[cfg(all(test, feature = "usb-queue"))]
mod pcm_tests;
