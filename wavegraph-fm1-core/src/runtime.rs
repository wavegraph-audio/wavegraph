//! FM-1 transport and DAC service.
use crate::{
    AudioBlock, BootStatus, Job, Render,
    control::{Controller, EditQueue, Host, Revision},
    handoff::Handoff,
    peer,
};
use core::sync::atomic::{AtomicU32, Ordering, fence};
use fm1::{
    Board,
    time::{Timers, cycles},
};
use fm1_audio::{AudioPort, MasterLevel, Output, Refill};
use heapless::mpmc::Queue;
use static_cell::ConstStaticCell;
use wavegraph_audio::{Playback, fm1::Dac};
use wavegraph_dsp::mailbox::{Mailbox, Receiver, Sender};

type BlockJob<B> = Job<&'static mut B>;

struct Worker<R: Render> {
    renderer: R,
    jobs: Receiver<'static, BlockJob<R::Block>>,
    completed: Sender<'static, BlockJob<R::Block>>,
}

/// Declare the one DSP worker in your firmware.
///
/// Put `wavegraph_fm1_core::dsp_worker!(static DSP: Tone);` beside your
/// RTICX tasks, where `Tone` implements [`Render`]. This emits the CPU1
/// entry symbol and a static [`Runtime`] named `DSP`. In CPU0's `init`, call
/// [`Runtime::boot`] or [`Runtime::boot_with_timers`] once on that static.
/// Mix multiple instruments in one renderer. A second invocation would
/// define the entry symbol twice.
#[macro_export]
macro_rules! dsp_worker {
    ($vis:vis static $name:ident: $renderer:ty) => {
        $vis static $name: $crate::Runtime<$renderer> = $crate::Runtime::new();
        // SAFETY: the BSP readiness callback enters this worker once on CPU1.
        #[unsafe(no_mangle)]
        #[unsafe(link_section = ".cpu1.text.wavegraph_worker")]
        extern "C" fn wavegraph_dsp_main() -> ! {
            $name.run()
        }
    };
}

/// The connection between your RTICX application and one CPU1 renderer.
///
/// Declare this with [`dsp_worker!`](crate::dsp_worker). CPU0 moves the
/// renderer across once. From then on, two one-slot mailboxes carry the
/// same mutable block reference out and back. The samples stay in SRAM.
pub struct Runtime<R: Render> {
    boot: Queue<Worker<R>, 2>,
    ready: AtomicU32,
    jobs: ConstStaticCell<Mailbox<BlockJob<R::Block>>>,
    done: ConstStaticCell<Mailbox<BlockJob<R::Block>>>,
}

impl<R: Render> core::fmt::Debug for Runtime<R> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Runtime").finish_non_exhaustive()
    }
}

impl<R: Render> Runtime<R> {
    #[doc(hidden)]
    #[must_use]
    #[expect(deprecated, reason = "the single enqueue precedes the single dequeue")]
    pub const fn new() -> Self {
        Self {
            boot: Queue::new(),
            ready: AtomicU32::new(0),
            jobs: ConstStaticCell::new(Mailbox::new()),
            done: ConstStaticCell::new(Mailbox::new()),
        }
    }

    /// Start the worker and acquire the CPU0 peripherals in RTICX `init`.
    ///
    /// This early boot path takes over TIMER4 for the handshake. If a
    /// peripheral needs the board clock with CPU1 held, take the board
    /// first and call [`Self::boot_with_timers`] after setup.
    ///
    /// Use [`Startup::start_blocking`] for a fixed graph. Use [`Startup::prime`]
    /// to keep an edit controller or wait in an async task. A failed handshake
    /// still returns the board so the panel can report [`Startup::status`].
    /// See the [startup example](crate::guide::project#what-runs-where).
    ///
    /// # Safety
    ///
    /// Meet the reset, stack, and interrupt requirements of [`peer::start`].
    /// Call once on CPU0 with interrupts masked, before taking the board.
    /// Use the static emitted by [`dsp_worker!`](crate::dsp_worker).
    ///
    /// # Panics
    ///
    /// Panics if the board is unavailable.
    #[must_use]
    pub unsafe fn boot(&'static self) -> (Board, Startup<R>) {
        // SAFETY: The caller owns the exclusive early boot context. No
        // board peripheral has reconfigured the handshake timer yet.
        let status = unsafe { fm1::cpu1::start() };
        let board = Board::take().expect("CPU0 board");
        (
            board,
            Startup {
                runtime: self,
                status,
            },
        )
    }

    /// Start the DSP worker after board setup without restarting TIMER4.
    ///
    /// Use this path when a peripheral needs the board clock with CPU1
    /// held. Finish setup, including radio calibration, before borrowing
    /// [`Board::timers`]. The timers remain available to the application
    /// even if [`Startup::status`] reports a failed handshake.
    ///
    /// # Safety
    ///
    /// Call once in CPU0 RTICX `init` on the static declared by
    /// [`dsp_worker!`](crate::dsp_worker), with interrupts still masked
    /// and CPU1 held since reset. Meet the launch requirements of
    /// [`fm1::cpu1::start_with_timers`] and the worker stack, storage,
    /// and handoff requirements of [`peer::start`]. CPU0 can stop CPU1
    /// even after its reply. Leave the runtime and worker storage reserved
    /// until reset. Never retry or combine this with [`Self::boot`].
    #[must_use]
    pub unsafe fn boot_with_timers(&'static self, timers: &Timers) -> Startup<R> {
        // SAFETY: The caller retains the masked startup context and the
        // same fixed worker and handoff as boot(). Board setup is complete.
        let status = unsafe { fm1::cpu1::start_with_timers(timers) };
        Startup {
            runtime: self,
            status,
        }
    }

    /// Transfer the graph to CPU1 after a successful [`peer::start`].
    /// CPU0 keeps the edit host. Use [`Driver::request`] to prime the first job.
    /// Choose this lower-level path if you already own an edit host or
    /// need a custom preparation step before submitting frame zero.
    ///
    /// # Panics
    /// Called more than once per boot.
    pub fn connect<P: Copy>(
        &'static self,
        renderer: R,
        slot: &'static mut R::Block,
        host: Host<'static, P>,
    ) -> Driver<R::Block, P> {
        let (send, jobs) = self.jobs.take().split();
        let (completed, recv) = self.done.take().split();
        self.boot
            .enqueue(Worker {
                renderer,
                jobs,
                completed,
            })
            .ok()
            .expect("one renderer per boot");
        // CPU1 polls a separate readiness word. Publish the initialized
        // renderer and both mailbox endpoints before it can observe the
        // ready value. The worker pairs this release with an acquire.
        fence(Ordering::SeqCst);
        self.ready.store(0x57a6_c319, Ordering::Release);
        fence(Ordering::SeqCst);
        Driver {
            handoff: Handoff::new(slot),
            jobs: send,
            done: recv,
            first: None,
            host,
            missing_since: None,
        }
    }

    #[inline(never)]
    fn take_worker(&self) -> Worker<R> {
        self.boot.dequeue().expect("CPU0 published the renderer")
    }

    #[doc(hidden)]
    #[inline(always)]
    pub fn run(&'static self) -> ! {
        // Answering the BSP challenge does not mean CPU0 accepted the
        // launch. Until connect publishes the worker, CPU1 can be held
        // here without owning a renderer, a mailbox endpoint, or a lock.
        while self.ready.load(Ordering::Acquire) != 0x57a6_c319 {
            fm1::storage::cpu1_checkpoint();
            core::hint::spin_loop();
        }
        fence(Ordering::SeqCst);
        let mut worker = self.take_worker();
        loop {
            // Publish the preceding result before parking, even with queued work.
            fm1::storage::cpu1_checkpoint();
            if let Some(job) = worker.jobs.try_recv() {
                worker.renderer.render(job.first_frame(), job.slot);
                worker
                    .completed
                    .try_send(job)
                    .ok()
                    .expect("one outstanding job");
            } else {
                core::hint::spin_loop();
            }
        }
    }
}

impl<R: Render> Default for Runtime<R> {
    fn default() -> Self {
        Self::new()
    }
}

/// The result of the CPU1 handshake, consumed when you start rendering.
///
/// [`Runtime::boot`] returns this separately from the board so you can
/// configure the panel, load saved settings, or allocate static buffers
/// before handing the renderer to CPU1.
#[derive(Debug)]
pub struct Startup<R: Render> {
    runtime: &'static Runtime<R>,
    status: BootStatus,
}

impl<R: Render> Startup<R> {
    /// Read the BSP's diagnostic code before moving this handle into [`Self::prime`].
    #[must_use]
    pub fn status(&self) -> BootStatus {
        self.status
    }

    /// Connect a renderer, submit its first block, and leave the DAC idle.
    ///
    /// Put the initial control values in `slot` before calling this method.
    /// `build` runs once on CPU0 if the handshake passed. Only its return
    /// value moves to CPU1. The controller stays with a CPU0 control task.
    ///
    /// Move the driver into a startup task and call [`Driver::wait_first`]
    /// with the deadline clock running. Then call [`crate::start_output`]
    /// with ALNK0 masked until the audio task owns both objects.
    ///
    /// If CPU1 failed to start, the renderer is never built and there is
    /// no driver. The controller reports
    /// [`CommitError::Closed`](crate::control::CommitError::Closed) so a
    /// control task cannot wait forever for an absent worker.
    ///
    /// # Panics
    ///
    /// Panics if this runtime has already been connected.
    #[must_use]
    pub fn prime<P: Copy>(
        self,
        slot: &'static mut R::Block,
        edits: &'static mut EditQueue<P>,
        build: impl FnOnce() -> R,
    ) -> (Controller<'static, P>, Option<Driver<R::Block, P>>) {
        let (controller, host) = edits.split();
        // Only CPU0 knows whether the reply arrived before the deadline
        // and passed the final fault checks. Keep both publication and the
        // first job behind that decision.
        let driver = (self.status == BootStatus::Passed).then(|| {
            let mut driver = self.runtime.connect(build(), slot, host);

            // The new controller cannot have queued an edit yet. Render
            // the initial contents of the slot at frame zero, revision zero.
            driver.request(|_, host| host.begin_block(|_| Ok(())));
            driver
        });
        (controller, driver)
    }

    /// Start a fixed graph synchronously in RTICX `init`.
    ///
    /// Supply the board's audio port, one static block, and a constructor
    /// for the renderer. This provides the unused edit queue, waits for
    /// the first samples, and starts the DAC muted. Hand both results to
    /// the ALNK0 task before enabling interrupts.
    ///
    /// # Errors
    ///
    /// [`StartError`] identifies which step failed. A worker failure
    /// leaves the DAC idle.
    ///
    /// # Panics
    ///
    /// Panics if called twice or if the runtime is already connected.
    pub fn start_blocking(
        self,
        port: AudioPort,
        slot: &'static mut R::Block,
        build: impl FnOnce() -> R,
    ) -> Result<(Driver<R::Block, ()>, Output), StartError> {
        static EDITS: ConstStaticCell<EditQueue<()>> = ConstStaticCell::new(EditQueue::new());
        let status = self.status;
        let (_, driver) = self.prime(slot, EDITS.take(), build);
        let mut driver = driver.ok_or(StartError::Boot(status))?;

        // The deadline clock is unavailable during init. Wait on TIMER4
        // while DMA is idle so cold initialization costs no audio halves.
        driver.wait_first_blocking().map_err(StartError::Worker)?;
        let output = crate::start_output(port).map_err(StartError::Output)?;
        Ok((driver, output))
    }
}

/// Which stage of [`Startup::start_blocking`] failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartError {
    /// The CPU1 startup handshake failed.
    Boot(BootStatus),
    /// The renderer failed before the first block was ready.
    Worker(Fault),
    /// The audio clock or DMA stream was unavailable.
    Output(fm1_audio::StartError),
}

/// A terminal worker failure. CPU0 has put CPU1 on hold.
///
/// A single missed half is recoverable and shows up in [`Refilled`].
/// On a fault, drop the driver to close pending edits and keep feeding
/// silence if DMA is still running. The worker may still own its block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Fault {
    /// The BSP reported a CPU1 exception or invalid status.
    Worker = 4,
    /// CPU1 did not return the slot for one second.
    Stalled = 5,
}

fn check(healthy: bool, elapsed: u32) -> Result<(), Fault> {
    let fault = if !healthy {
        Fault::Worker
    } else if elapsed >= Timers::CRYSTAL_HZ {
        Fault::Stalled
    } else {
        return Ok(());
    };
    peer::stop();
    Err(fault)
}

/// Outcome of a serviced DMA half, with read-only access to returned application data.
///
/// A job can arrive too late for its assigned half. Separately, CPU0
/// can start with the right job but miss the DMA write deadline.
///
/// | `result` | `current` | What the application can report |
/// | --- | --- | --- |
/// | `Written` | true | The output accepted this block. Publish its meters. |
/// | `Written` | false | The output accepted a silent fallback. |
/// | `Late` | either | The hardware moved on. Skip the meter update. |
#[derive(Debug)]
pub struct Refilled<'a, B> {
    /// Hardware submission status (Written or Late).
    pub result: Refill,
    /// The returned block matched this half's frame and the interval was unambiguous.
    pub current: bool,
    /// The DMA release interval included missed halves or was ambiguous.
    pub dma_gap: bool,
    /// Returned job, including stale results for diagnostics.
    pub completed: Option<Job<&'a B>>,
}

/// CPU0's handle to the DSP worker. Move it into the ALNK0 task.
///
/// `B` is the application's [`AudioBlock`]. `P` is a copyable edit such as
/// a preset ID, or `()` for a fixed graph. The driver owns the host half of
/// the edit queue for the lifetime of the session.
///
/// Start with [`refill`](Self::refill) and [`request`](Self::request).
/// For USB capture or a scope, use [`refill_with_tap`](Self::refill_with_tap)
/// in place of `refill`. The [controls guide](crate::guide::controls)
/// follows one fader through this loop.
#[derive(Debug)]
pub struct Driver<B: AudioBlock, P: 'static> {
    handoff: Handoff<'static, B>,
    jobs: Sender<'static, BlockJob<B>>,
    done: Receiver<'static, BlockJob<B>>,
    first: Option<BlockJob<B>>,
    host: Host<'static, P>,
    missing_since: Option<u32>,
}

impl<B: AudioBlock, P: Copy> Driver<B, P> {
    /// Snapshot application inputs and submit the next job if the block is free.
    ///
    /// After [`Self::refill`] returns `Ok(Some(_))`, read any meters from the
    /// returned job, then call this once. [`Startup::prime`] already made
    /// the initial request. If CPU1 still owns the block, this call skips
    /// `prepare` entirely. Drain queued input inside the closure so you do
    /// not discard a key press on a missed deadline.
    ///
    /// Call [`Host::begin_block`] once inside `prepare` and return its revision.
    /// The driver uses that revision to acknowledge edits on submission.
    ///
    /// # Panics
    ///
    /// Panics if a free block and an outstanding request coexist, which
    /// would violate the single-block ownership invariant.
    pub fn request(&mut self, prepare: impl FnOnce(&mut B, &mut Host<'_, P>) -> Revision) {
        if let Some(job) = self.handoff.issue(|block| prepare(block, &mut self.host)) {
            self.jobs
                .try_send(job)
                .ok()
                .expect("free slot implies empty job queue");
        }
    }

    /// Wait for the first result in an async startup task after [`Startup::prime`].
    /// TIMER4 and the RTICX deadline clock must already be running. Reserve
    /// a deadline timer slot for this task. Each sleep lets other tasks run
    /// while the renderer prepares its first block.
    ///
    /// # Errors
    /// Returns the terminal worker fault after holding CPU1.
    pub async fn wait_first(&mut self) -> Result<(), Fault> {
        // Hosted rustdoc reads this signature without building the RTICX
        // code generator. Firmware and tests use the board's real clock.
        #[cfg(any(target_os = "none", test))]
        use fm1_rticx::time::{DeadlineClock, ExtU32, Timebase};

        let start = cycles();
        while !self.poll_first(start)? {
            DeadlineClock::delay(250.micros()).await;
        }
        Ok(())
    }

    /// Wait synchronously in RTICX init with TIMER4 running and DMA idle.
    /// Call after requesting the first block. Prefer [`Startup::start_blocking`]
    /// when the application has no live graph edits.
    ///
    /// # Errors
    /// Returns the terminal worker fault after holding CPU1.
    pub fn wait_first_blocking(&mut self) -> Result<(), Fault> {
        let start = cycles();
        while !self.poll_first(start)? {
            core::hint::spin_loop();
        }
        Ok(())
    }

    fn poll_first(&mut self, start: u32) -> Result<bool, Fault> {
        check(peer::healthy(), cycles().wrapping_sub(start))?;
        if self.first.is_none() {
            self.first = self.done.try_recv();
        }
        Ok(self.first.is_some())
    }

    /// Recover the slot before a pause, for example to save settings to flash.
    ///
    /// Stop issuing jobs and call from the audio owner until this returns
    /// true. A returned block is recycled without playing it or acknowledging
    /// its edits. This does not stop DMA or perform the BSP's flash handshake.
    /// The [storage notes](crate::guide::controls#if-audio-stops) cover the
    /// other steps.
    pub fn park(&mut self) -> bool {
        self.missing_since = None;
        self.handoff
            .park(self.first.take().or_else(|| self.done.try_recv()))
    }

    /// Service ALNK0 once. A miss leaves the cleared half silent. Only a current
    /// block written to the DAC acknowledges an edit. None means no half was due.
    ///
    /// # Errors
    /// A terminal fault holds CPU1. Drop the driver and service silence thereafter.
    pub fn refill(
        &mut self,
        output: &mut Output,
        master: MasterLevel,
    ) -> Result<Option<Refilled<'_, B>>, Fault> {
        self.refill_with_tap(output, master, |_, _| {})
    }

    /// Service one half and tap it only after the DAC confirms a complete write.
    /// The tap borrows the current render job (before MASTER) and the committed
    /// DAC samples (after MASTER). A committed silent fallback has no job.
    /// Late and spurious interrupts never call the tap.
    /// The tap runs in the audio interrupt. Copy to a bounded queue and
    /// leave encoding, drawing, or blocking I/O to a lower-priority task.
    ///
    /// # Errors
    /// Reports the same terminal worker faults as [`Self::refill`]. A committed
    /// silent half is delivered even if this call also detects a worker fault.
    pub fn refill_with_tap(
        &mut self,
        output: &mut Output,
        master: MasterLevel,
        tap: impl FnOnce(Option<&B>, &fm1_audio::OutputBlock),
    ) -> Result<Option<Refilled<'_, B>>, Fault> {
        self.refill_with_ready_wait(output, master, 0, tap)
    }

    /// Refill and tap as in [`Self::refill_with_tap`], allowing a current worker to
    /// finish after IRQ entry. The inactive DMA half remains writable until the
    /// following boundary. The wait includes time already spent in this call and
    /// is capped at a quarter of a half period, in TIMER4 ticks. Use zero
    /// for the ordinary nonblocking path. A longer wait trades time that
    /// CPU0 could spend servicing other tasks for a chance to avoid silence.
    ///
    /// # Errors
    /// Returns the same worker faults as [`Self::refill_with_tap`].
    pub fn refill_with_ready_wait(
        &mut self,
        output: &mut Output,
        master: MasterLevel,
        wait_ticks: u32,
        tap: impl FnOnce(Option<&B>, &fm1_audio::OutputBlock),
    ) -> Result<Option<Refilled<'_, B>>, Fault> {
        let started = cycles();
        let healthy = peer::healthy();
        let mut done = None;
        let mut current = false;
        let mut dma_gap = false;

        // The DMA release interval advances the output timeline before
        // we compare it with a job's frame. A job saved at startup gets
        // first use. Later results arrive in the completion mailbox.
        let Ok(result) = Dac(output, master).render(|out, interval| {
            dma_gap = self.handoff.observe(interval);
            if healthy {
                done = self.first.take().or_else(|| self.done.try_recv());

                // A gap or a previous miss means the outstanding job is
                // already stale. Otherwise allow up to 128 * 544 / 4 =
                // 17,408 TIMER4 ticks (about 725 us), including elapsed
                // service time. Wrapping subtraction handles timer rollover.
                if done.is_none() && !dma_gap && self.missing_since.is_none() && wait_ticks != 0 {
                    let limit = wait_ticks.min(fm1_audio::BLOCK_TICKS / 4);
                    while cycles().wrapping_sub(started) < limit {
                        done = self.done.try_recv();
                        if done.is_some() {
                            break;
                        }
                        core::hint::spin_loop();
                    }
                }

                current = self.handoff.fill(out, done.as_ref());
            }
        });

        // A spurious interrupt neither spends a half nor starts a stall.
        // Even a stale completion proves the worker returned the slot.
        let result = result.into();
        if result == Refill::WouldBlock {
            return Ok(None);
        }
        let health = if done.is_some() {
            self.missing_since = None;
            Ok(())
        } else {
            check(
                healthy,
                started.wrapping_sub(*self.missing_since.get_or_insert(started)),
            )
        };

        // Finish the output transaction before reporting a fault. A tap
        // must still see any silent half that the hardware accepted.
        let completed = self
            .handoff
            .finish(&mut self.host, result, &mut done, |job| {
                tap(job, output.block());
            });
        health?;
        Ok(Some(Refilled {
            result,
            current,
            dma_gap,
            completed,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OUTPUT_FRAMES, control::CommitError};
    use core::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    type Mono = [i32; OUTPUT_FRAMES];
    struct Tone;

    impl Render for Tone {
        type Block = Mono;

        fn render(&mut self, _: u64, _: &mut Mono) {}
    }

    // Exercise the actual boot queue and mailboxes without touching CPU
    // registers. Each test owns one runtime, just like a firmware image.
    #[test]
    fn prime_sends_the_initial_slot_once_at_frame_zero() {
        static DSP: Runtime<Tone> = Runtime::new();
        static SLOT: ConstStaticCell<Mono> = ConstStaticCell::new([17; OUTPUT_FRAMES]);
        static EDITS: ConstStaticCell<EditQueue<bool>> = ConstStaticCell::new(EditQueue::new());
        let startup = Startup {
            runtime: &DSP,
            status: BootStatus::Passed,
        };

        let (_, driver) = startup.prime(SLOT.take(), EDITS.take(), || Tone);
        let mut driver = driver.expect("worker ready");
        assert_ne!(DSP.ready.load(Ordering::Acquire), 0);
        let mut worker = DSP.take_worker();
        let first = worker.jobs.try_recv().expect("initial job");
        assert_eq!(first.first_frame(), 0);
        assert_eq!(first.slot[0], 17);

        // An empty request mailbox does not imply that the slot is free.
        driver.request(|_, _| unreachable!("CPU1 still owns the slot"));
        assert!(worker.jobs.try_recv().is_none());
    }

    #[test]
    fn failed_boot_skips_construction_and_closes_the_edit_queue() {
        // A late reply and a late fault can both occur after CPU1 entered
        // run(). A cache claim prevents launch altogether. Each simulated
        // boot owns fresh storage because a failed launch cannot be retried.
        const FAILURES: [BootStatus; 3] = [
            BootStatus::Timeout,
            BootStatus::Fault,
            BootStatus::CacheRamInUse,
        ];
        type Boot = (Runtime<Tone>, Mono, EditQueue<bool>);
        static BOOTS: [ConstStaticCell<Boot>; FAILURES.len()] = [const {
            ConstStaticCell::new((Runtime::new(), [0; OUTPUT_FRAMES], EditQueue::new()))
        }; FAILURES.len()];

        for (boot, status) in BOOTS.iter().zip(FAILURES) {
            let (runtime, slot, edits) = boot.take();
            let startup = Startup { runtime, status };
            assert_eq!(startup.status(), status);
            let (mut controller, driver) =
                startup.prime(slot, edits, || unreachable!("CPU0 rejected the launch"));
            assert!(driver.is_none());
            assert_eq!(runtime.ready.load(Ordering::Acquire), 0);
            assert!(runtime.boot.dequeue().is_none());

            let mut edit = pin!(controller.commit(true));
            let mut cx = Context::from_waker(Waker::noop());
            assert_eq!(
                edit.as_mut().poll(&mut cx),
                Poll::Ready(Err(CommitError::Closed))
            );
        }
    }
}
