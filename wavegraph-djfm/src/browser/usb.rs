//! The only USB0 owner. Keep the radio and the player's recovery chord live
//! during enumeration, disconnect debounce, and asynchronous sector reads.

use super::{
    Browser, Catalog, Command, Dwell, View,
    drive::Label,
    reconnect::{Exchange, ReadBuffer, Recovery, Server, poll_read},
    role::{self, Next, Search},
};
use crate::{controls::Controls, stream::Player};
use core::{
    fmt::Write as _,
    pin::{Pin, pin},
    task::{Context, Poll},
};
use embassy_futures::select::{Either, select};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, Instant, Timer, with_timeout};
#[cfg(feature = "usb-irq")]
use fm1::usb_host::InterruptStorageHost as StorageHost;
#[cfg(not(feature = "usb-irq"))]
use fm1::usb_host::StorageHost;
use fm1::{
    usb::{UsbPort, UsbProbe},
    usb_host::{Error as UsbError, Port},
    usb_midi::{MidiDevice, update::FirmwareUpdate},
};
use fm1_fat32::{Error, usb};

/// The display task retains this line across remounts. Do not mutate the
/// drive to diagnose a failed read, or hold references to its old port.
pub(crate) static FAILURE: Signal<CriticalSectionRawMutex, [u8; 32]> = Signal::new();

fn record(action: &str, error: core::fmt::Arguments<'_>) {
    let mut line = heapless::String::<64>::new();
    let _ = write!(line, "USB {action} {error}");
    let mut row = [b' '; 32];
    for (cell, byte) in row.iter_mut().zip(line.bytes()) {
        *cell = if byte.is_ascii_graphic() || byte == b' ' {
            byte
        } else {
            b'?'
        };
    }
    FAILURE.signal(row);
}

/// The queue in Controls preserves actions. A wake only says to check it.
pub(super) static WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// The display can skip old snapshots while SPI is busy.
pub(crate) static PAGE: Signal<CriticalSectionRawMutex, View> = Signal::new();

// Construct the catalog once in zero-initialized RAM. Keep setup out of
// the poll frame used during enumeration and directory transfers.
#[inline(never)]
fn storage() -> &'static mut Catalog {
    static INDEX: static_cell::StaticCell<Catalog> = static_cell::StaticCell::new();
    INDEX.init_with(Catalog::new)
}

/// Keep the mounted session's scratch space out of decoder setup on SOFT0.
/// Setup uses about 30 KiB and a USB poll can reserve another 24 KiB.
/// Do not stack their scratch spaces on the supervisor stack.
/// The boundary must be on the poll itself, not the future constructor.
#[inline(never)]
fn poll_session<F: Future>(
    exchange: &Exchange,
    session: Pin<&mut F>,
    cx: &mut Context<'_>,
) -> Poll<F::Output> {
    exchange.poll_audio(session, cx, fm1::time::cycles)
}

fn waiting() {
    PAGE.signal(View::message(
        "Waiting for USB",
        "Connect a powered FAT32 stick",
    ));
}

/// A new drive starts with no old gestures, file handles, or bookmarks.
/// Poll from startup so a performer can confirm a drive from the decks.
pub(crate) async fn run(
    port: UsbPort,
    archive: &crate::hot_cues::Shared,
    mut input: impl FnMut(&mut dyn FnMut(&mut Controls)),
) -> (MidiDevice, FirmwareUpdate) {
    if fm1::identity::chip_id() != Some(0x6f01) {
        let mut page = View::message("USB host unavailable", "Requires a qualified FM-1");
        page.usb_error = true;
        PAGE.signal(page);
        core::future::pending::<()>().await;
    }
    let mut socket = Socket::Probe(port.probe());
    let catalog = storage();
    #[cfg(feature = "usb-queue")]
    let mut buffer = {
        // Exactly the two former ReadBuffer runs. Their ownership can
        // move through PUMP even if a CPU0 future is forgotten.
        static PAGES: static_cell::ConstStaticCell<[[[u8; 512]; 8]; 2]> =
            static_cell::ConstStaticCell::new([[[0; 512]; 8]; 2]);
        ReadBuffer::from_pages(PAGES.take())
    };
    let mut player = Player::take();
    let mut mount = Recovery::default();
    let mut drive_after = 0;
    waiting();
    loop {
        let mut started = now();
        let exchange = Exchange::default();
        let result = {
            let owner = serve(
                &mut socket,
                #[cfg(feature = "usb-queue")]
                &mut buffer,
                &exchange,
                mount.limit(),
                &mut started,
                drive_after,
            );
            #[cfg(feature = "usb-queue")]
            let mut retained = pin!(owner);
            #[cfg(feature = "usb-queue")]
            let owner = retained.as_mut();
            let result = {
                let mut active = pin!(select(
                    owner,
                    session(&exchange, &mut input, catalog, &mut player, archive)
                ));
                core::future::poll_fn(|cx| poll_session(&exchange, active.as_mut(), cx)).await
            };
            #[cfg(feature = "usb-queue")]
            if matches!(result, Either::Second(_)) && exchange.pair_active.get() {
                // A rescan or orderly consumer exit can race the speculative
                // tail. Keep the owner and its original deadline alive.
                exchange.closing.set(true);
                let _exit = retained.as_mut().await;
            }
            result
        };
        let exit = match result {
            Either::First(exit) => exit,
            Either::Second(Ok(())) => Exit::Rescan,
            Either::Second(Err(error)) => {
                record(exchange.action.get(), format_args!("{error:?}"));
                Exit::Unreadable
            }
        };
        // Both futures have dropped. No failed DMA session, queued LOAD or
        // logical file can cross an explicit rescan or a change of medium.
        archive.borrow_mut().detach();
        input(&mut |controls| {
            controls.clear_usb();
            let _ = controls.browser.take(true);
        });
        player.clear();
        catalog.clear();
        // A cancelled probe may have announced a drive while it was
        // waiting for backoff. Re-arm it so the next search sees it.
        if matches!(socket, Socket::Probe(_)) && !matches!(exit, Exit::Unsupported) {
            socket.switch(|port| Socket::Probe(port.probe()));
        }
        drive_after = 0;
        let incomplete = matches!(exit, Exit::Unreadable) && !exchange.mounted.get();
        if let Some(wait) = mount.retry_mount(incomplete, started, now()) {
            drive_after = now().saturating_add(wait);
            continue;
        }
        let (title, hint) = match exit {
            Exit::Computer => {
                // Only a configured computer displaced the volume. Remember
                // whether the user was at the decks or waiting for a drive.
                let Socket::Midi(device) = &mut socket else {
                    unreachable!()
                };
                waiting();
                let mut previous = crate::startup::Startup::Waiting;
                input(&mut |c| {
                    previous = c.startup;
                    c.browser = super::Input::new();
                });
                let request = role::run(device, |state| {
                    input(&mut |c| c.startup = crate::startup::Startup::Computer(state));
                })
                .await;
                if let Some(update) = request {
                    // The drive and its borrowed transfers have already dropped.
                    // Move the configured device without resetting USB0.
                    let Socket::Midi(device) = socket else {
                        unreachable!()
                    };
                    return (device, update);
                }
                input(&mut |c| c.startup = previous);
                waiting();
                continue;
            }
            Exit::Changed | Exit::Rescan | Exit::Empty => {
                waiting();
                continue;
            }
            Exit::Unsupported => ("Unsupported USB device", "One drive, no hub"),
            Exit::Timeout => ("USB drive unavailable", "Check drive and OTG power"),
            Exit::Unreadable => ("Cannot read USB drive", "Check drive and FAT32 format"),
        };
        let mut page = View::message(title, hint);
        page.usb_error = true;
        PAGE.signal(page);
        // Never leave a possibly unconfigured computer attached and
        // unpolled for the duration of an error message.
        drive_after = now().saturating_add(1200);
    }
}

/// A spent connection never returns to the live path. An idle empty
/// socket is ordinary at boot. A changed volume starts a fresh library.
#[derive(Clone, Copy, Debug)]
enum Exit {
    Computer,
    Empty,
    Changed,
    Rescan,
    Unreadable,
    Unsupported,
    Timeout,
}

#[cfg(feature = "usb-meter")]
mod samples {
    use super::super::meter::Report;
    use core::cell::Cell;
    use critical_section::Mutex;

    static LAST: Mutex<Cell<Option<(u64, Report)>>> = Mutex::new(Cell::new(None));

    pub(super) fn set(report: Option<(u64, Report)>) {
        critical_section::with(|cs| LAST.borrow(cs).set(report));
    }

    pub(crate) fn current() -> Option<Report> {
        let (end, report) = critical_section::with(|cs| LAST.borrow(cs).get())?;
        (super::now().saturating_sub(end) < 2000).then_some(report)
    }
}
#[cfg(feature = "usb-meter")]
pub(crate) use samples::current as usb_sample;

fn now() -> u64 {
    Instant::now().as_millis()
}

/// Embassy's ordinary with_deadline prefers work when both futures
/// finish together. Give an expired recovery timer priority instead,
/// including on the first poll after a disconnect debounce.
async fn before<T>(
    limit: Instant,
    operation: impl Future<Output = Result<T, UsbError>>,
) -> Result<T, UsbError> {
    if Instant::now() >= limit {
        return Err(UsbError::NotReady);
    }
    match select(Timer::at(limit), operation).await {
        Either::First(()) => Err(UsbError::NotReady),
        Either::Second(result) => result,
    }
}

/// Each attempt owns all USB-specific borrows. A deadline or failed I/O
/// drops the drive, device, bus and port together. No cursor or controller
/// reference to the old transport crosses the next call to embassy_port.
async fn connection(
    port: &Port<'_>,
    #[cfg(feature = "usb-queue")] buffer: &mut ReadBuffer,
    exchange: &Exchange,
    server: &mut Server,
    recovery: &mut Recovery,
    started: &mut u64,
) -> Result<Exit, UsbError> {
    #[cfg(feature = "usb-meter")]
    samples::set(None);
    let deadline = Instant::from_millis(recovery.deadline(*started));
    let bus = usb::BusState::new();
    let device = before(deadline, usb::enumerate(port, &bus)).await?;
    let mut drive = before(deadline, device.open()).await?;
    // The queued build retains raw storage across connections. No tag
    // survives a handoff, even when the new medium has identical LBAs.
    #[cfg(feature = "usb-queue")]
    buffer.forget();
    #[cfg(not(feature = "usb-queue"))]
    let buffer = &mut ReadBuffer::new();
    if !before(
        deadline,
        server.attach(exchange, &mut drive, &mut buffer.sectors[0]),
    )
    .await?
    {
        return Ok(Exit::Changed);
    }

    #[cfg(feature = "usb-meter")]
    let mut meter = super::meter::Meter::new(now());
    #[cfg(feature = "usb-irq")]
    let mut baseline = port.bulk_in_stats().unwrap_or_default();

    // A verified reattachment completes an idle disconnect. For an
    // outstanding read keep the original deadline through the replay.
    if !server.has_pending(exchange) {
        recovery.recovered();
    }
    loop {
        *started = now();
        if port.disconnected().await {
            return Err(UsbError::Disconnected);
        }
        // Poll for removal even when FAT is serving cache hits. Only an
        // idle wait is cancelled here. A cancelled transfer ends this port.
        if !server.has_pending(exchange)
            && with_timeout(Duration::from_millis(100), server.requested(exchange))
                .await
                .is_err()
        {
            continue;
        }
        // Cached sectors need no physical timer. Each actual command,
        // including status, must still finish within the recovery window.
        #[cfg(feature = "usb-meter")]
        let mut sample = None;
        #[cfg(feature = "usb-queue")]
        let mut paired = false;
        #[cfg(not(feature = "usb-queue"))]
        let paired = false;
        #[cfg(feature = "usb-queue")]
        {
            server.requested(exchange).await;
            if let Some(plan) = server.ahead(exchange, buffer) {
                let page = buffer.pages[plan.victim]
                    .storage()
                    .ok_or(UsbError::NotReady)?;
                if drive.take_queued(plan.block, page) {
                    // The ordinary hit path below records the demanded
                    // sector exactly once. No time or bytes charged twice.
                    server.install(buffer, &plan);
                    meter.hit();
                } else if let Some(next) = plan.next {
                    server.begin_pair(buffer, &plan);
                    *started = now();
                    let limit = recovery
                        .deadline(*started)
                        .min(started.saturating_add(1200));
                    let mut timing = super::meter::Read::default();
                    exchange.pair_active.set(true);
                    let result = {
                        let mut job = pin!(drive.read_queued_irq(
                            plan.block,
                            next,
                            &mut buffer.pages[plan.victim],
                            |group| server.publish_first(exchange, plan.block, &group[0])
                        ));
                        let operation = core::future::poll_fn(|cx| {
                            if exchange.closing.get() {
                                port.discard_queued();
                            }
                            timing.enter(fm1::time::cycles());
                            let r = poll_read(
                                job.as_mut(),
                                cx,
                                true,
                                || port.bulk_in_armed(),
                                fm1::time::cycles,
                            );
                            timing.leave(fm1::time::cycles());
                            r
                        });
                        before(Instant::from_millis(limit), operation).await
                    };
                    exchange.pair_active.set(false);
                    let result = result?;
                    if exchange.closing.get() {
                        return Ok(Exit::Rescan);
                    }
                    if !result.delivered {
                        return Err(UsbError::Protocol);
                    }
                    server.install(buffer, &plan);
                    let end = now();
                    meter.pair(result.gap);
                    sample = meter
                        .complete(end, plan.block, if result.issued { 16 } else { 8 }, &timing)
                        .map(|report| (end, report));
                    paired = true;
                }
            }
        }
        if !paired {
            server
                .transfer(exchange, buffer, async |lba, sectors| {
                    *started = now();
                    let limit = recovery
                        .deadline(*started)
                        .min(started.saturating_add(1200));
                    let audio = exchange.action.get() == "AUDIO";
                    #[cfg(feature = "usb-meter")]
                    let (n, mut timing) = (
                        u16::try_from(sectors.len()).unwrap_or(u16::MAX),
                        super::meter::Read::default(),
                    );
                    #[cfg(feature = "usb-command")]
                    let mut read = pin!(async {
                        // Only an exact full run can use the autonomous command.
                        // The end of a file and single-sector recovery still work.
                        if let Ok(group) = (&mut *sectors).try_into() {
                            drive.read_eight_irq(lba, group).await
                        } else {
                            drive.read(lba, sectors).await
                        }
                    });
                    #[cfg(not(feature = "usb-command"))]
                    let mut read = pin!(drive.read(lba, sectors));
                    let operation = core::future::poll_fn(|cx| {
                        #[cfg(feature = "usb-meter")]
                        timing.enter(fm1::time::cycles());
                        // Coalesce audio wrapper polls in both builds. Yield
                        // an armed batch only after installing the Service waker.
                        #[cfg(feature = "usb-irq")]
                        let armed = || port.bulk_in_armed();
                        #[cfg(not(feature = "usb-irq"))]
                        let armed = || false;
                        let result = poll_read(read.as_mut(), cx, audio, armed, fm1::time::cycles);
                        #[cfg(feature = "usb-meter")]
                        timing.leave(fm1::time::cycles());
                        result
                    });
                    let result = before(Instant::from_millis(limit), operation).await;
                    #[cfg(feature = "usb-meter")]
                    if result.is_ok() {
                        let end = now();
                        sample = meter
                            .complete(end, lba, n, &timing)
                            .map(|report| (end, report));
                    }
                    result
                })
                .await?;
        }
        #[cfg(feature = "usb-meter")]
        if let Some((end, mut report)) = sample {
            // The first call on a reattached port may just have counted
            // a cancelled burst. Report the policy after that transition.
            report.singles_only = server.singles_only();
            #[cfg(feature = "usb-irq")]
            {
                let stats = port.bulk_in_stats().unwrap_or_default();
                report.irq = u16::try_from(stats.irq_packets.saturating_sub(baseline.irq_packets))
                    .unwrap_or(u16::MAX);
                report.assist = u16::try_from(
                    stats
                        .assisted_packets
                        .saturating_sub(baseline.assisted_packets),
                )
                .unwrap_or(u16::MAX);
                baseline = stats;
            }
            samples::set(Some((end, report)));
        }
        recovery.recovered();
    }
}

/// Keep a failed LBA, the medium fingerprint and one absolute deadline
/// across failed probes. Repeating a READ is safe. Nothing here can send
/// a write, interpret a browser gesture, or advance a decoder.
async fn serve(
    socket: &mut Socket,
    #[cfg(feature = "usb-queue")] buffer: &mut ReadBuffer,
    exchange: &Exchange,
    mount_limit: Option<u64>,
    started: &mut u64,
    drive_after: u64,
) -> Exit {
    // A boot failure may require a whole new logical mount. Replacing
    // its exchange must not buy another eight seconds. A healthy initial
    // library scan has no arbitrary total time limit.
    let mount_expired = async {
        if let Some(until) = mount_limit {
            Timer::at(Instant::from_millis(until)).await;
            if !exchange.mounted.get() {
                return Exit::Unreadable;
            }
        } else if drive_after != 0 {
            // Re-arm the one-shot error notice even if the port stays
            // empty. A computer can complete detection before this timer.
            Timer::at(Instant::from_millis(drive_after)).await;
            waiting();
        }
        core::future::pending().await
    };
    match select(
        mount_expired,
        physical(
            socket,
            #[cfg(feature = "usb-queue")]
            buffer,
            exchange,
            started,
            drive_after,
        ),
    )
    .await
    {
        Either::First(exit) | Either::Second(exit) => exit,
    }
}

/// Keep ownership outside both selects. A rescan or a mount timeout can
/// cancel any await, including device enumeration. Only the synchronous
/// handoff below moves the token, after all driver borrows have ended.
enum Socket {
    Probe(UsbProbe),
    Host(StorageHost),
    Midi(MidiDevice),
    Switching,
}

impl Socket {
    fn switch(&mut self, next: impl FnOnce(UsbPort) -> Self) {
        let port = match core::mem::replace(self, Self::Switching) {
            Self::Probe(probe) => probe.into_port(),
            Self::Host(host) => host.into_port(),
            Self::Midi(midi) => midi.into_port(),
            Self::Switching => unreachable!(),
        };
        *self = next(port);
    }

    /// Idle sockets have no timeout. During recovery retain the original
    /// deadline, server fingerprint, outstanding read, and playback queues.
    async fn detect(
        &mut self,
        until: Option<u64>,
        drive_after: u64,
    ) -> Result<&mut StorageHost, Exit> {
        let mut search = Search::after(drive_after);
        'search: loop {
            // A fresh probe also reports a replacement with the same line
            // signature. Only Server::attach can establish drive identity.
            if !matches!(self, Self::Probe(_)) {
                self.switch(|port| Self::Probe(port.probe()));
            }
            let Self::Probe(probe) = self else {
                unreachable!()
            };
            loop {
                match search.observe(now(), until, probe.poll()) {
                    Next::Drive => {
                        self.switch(|port| {
                            // SAFETY: Qualified FM-1 and powered drive only. Single
                            // USB0 owner on CPU0, 2 KiB RX arenas, 68-byte EP1 TX.
                            // Requires DMA retirement on completion + SSYNC, on
                            // terminal errors and on reset before any role change.
                            // IRQ mode requires qualified reuse of one full DMA
                            // arena by EP0 and EP1 RX, with no idle endpoint DMA,
                            // no late accesses across endpoint switches and no
                            // stale address or RxPktRdy after reset or reissue.
                            // Only UsbIn and the TIMER5 watchdog service EP1.
                            // usb-command also requires clean TX completion
                            // (TxPktRdy and FIFO empty) to retire CBW reads
                            // before USB0 advances to the first IN token.
                            unsafe {
                                #[cfg(feature = "usb-irq")]
                                let host = port.into_interrupt_storage_host();
                                #[cfg(not(feature = "usb-irq"))]
                                let host = port.into_storage_host();
                                Self::Host(host)
                            }
                        });
                        let Self::Host(host) = self else {
                            unreachable!()
                        };
                        return Ok(host);
                    }
                    Next::Reprobe => {
                        self.switch(|port| Self::Probe(port.probe()));
                        continue 'search;
                    }
                    Next::TryMidi => break,
                    Next::Unsupported => return Err(Exit::Unsupported),
                    Next::Expired => return Err(Exit::Timeout),
                    Next::Wait => Timer::after_millis(1).await,
                }
            }
            // A charger can also assert the pull-down. Only a configured
            // computer may interrupt recovery before its deadline.
            self.switch(|port| Self::Midi(role::begin(port)));
            let Self::Midi(device) = self else {
                unreachable!()
            };
            if role::configured(device, until).await {
                return Err(Exit::Computer);
            }
        }
    }
}

async fn physical(
    socket: &mut Socket,
    #[cfg(feature = "usb-queue")] buffer: &mut ReadBuffer,
    exchange: &Exchange,
    mount_started: &mut u64,
    mut drive_after: u64,
) -> Exit {
    let mut server = Server::default();
    let mut recovery = Recovery::default();
    loop {
        let host = match socket.detect(recovery.limit(), drive_after).await {
            Ok(host) => host,
            Err(exit) => return exit,
        };
        let mut started = now();
        if recovery.limit().is_none() {
            *mount_started = started;
        }
        #[cfg(feature = "usb-irq")]
        let error = match host
            .with_port_async(async |port| {
                match connection(
                    port,
                    #[cfg(feature = "usb-queue")]
                    buffer,
                    exchange,
                    &mut server,
                    &mut recovery,
                    &mut started,
                )
                .await
                {
                    Err(UsbError::Transfer) => Err(port.last_error().unwrap_or(UsbError::Transfer)),
                    result => result,
                }
            })
            .await
        {
            Ok(exit) => return exit,
            Err(error) => error,
        };
        #[cfg(not(feature = "usb-irq"))]
        let error = {
            let port = host.embassy_port();
            match connection(&port, exchange, &mut server, &mut recovery, &mut started).await {
                Ok(exit) => return exit,
                Err(UsbError::Transfer) => port.last_error().unwrap_or(UsbError::Transfer),
                Err(other) => other,
            }
        };
        #[cfg(feature = "usb-queue")]
        if exchange.closing.get() {
            return Exit::Unreadable;
        }
        if !server.attached_before() && error == UsbError::Disconnected {
            return Exit::Empty;
        }
        let action = exchange.action.get();
        match error {
            UsbError::PacketTimeout { packet, status } => {
                record(action, format_args!("TO {status:02X} {packet}"));
            }
            UsbError::RegisterTimeout { register, write } => {
                let op = if write { "WR" } else { "RD" };
                record(action, format_args!("REG {op} {register:02X}"));
            }
            // An absent socket during the next probe should not overwrite
            // the original packet or register timeout on HOME.
            UsbError::Disconnected if recovery.limit().is_some() => {}
            other => record(action, format_args!("{other:?}")),
        }
        if server.attached_before() && !server.identifiable() && !exchange.mounted.get() {
            // Cannot attach an unknown device to the current volume. An
            // incomplete initial mount is inexpensive to restart.
            return Exit::Unreadable;
        }
        let terminal = if error == UsbError::Unsupported {
            Exit::Unsupported
        } else {
            Exit::Timeout
        };
        let Some(ms) = recovery.retry(started, now()) else {
            return terminal;
        };
        drive_after = now().saturating_add(ms);
    }
}

async fn session(
    exchange: &Exchange,
    input: &mut impl FnMut(&mut dyn FnMut(&mut Controls)),
    catalog: &mut Catalog,
    player: &mut Player<'_>,
    archive: &crate::hot_cues::Shared,
) -> Result<(), Error<core::convert::Infallible>> {
    exchange.action.set("MOUNT");
    let drive = exchange.open().await;
    let label = Label::default();
    let mut volume = label.mount(drive).await?;
    catalog.cache = super::cache::Cache::new();
    exchange.awaiting_root.set(true);
    let mut browser = Browser::new(volume.open_root(), catalog);
    browser.initialize(&mut volume).await?;
    browser.volume = label.name();
    input(&mut |c| {
        let _ = c.browser.take(true);
        c.startup.mount(true);
    });
    PAGE.signal(browser.view());

    // Each visit and each new selection starts its own dwell interval.
    // Never cancel a sector transfer. Retire its result at the next turn.
    let mut dwell = Dwell::default();
    loop {
        exchange.action.set("AUDIO");
        let pumped = player
            .pump_with_demand(
                &mut volume,
                input,
                #[cfg(feature = "usb-queue")]
                Some(&exchange.pcm),
            )
            .await?;
        // Move changes into the index before another LOAD can replace
        // either path. No path scan or index lookup on ordinary packets.
        let mut refreshed = false;
        for (i, slot) in browser.loaded.iter().enumerate() {
            if let Some((bpm, key)) = player.take_estimate(i)
                && let Some(track) = slot
            {
                let cache = &mut browser.catalog.cache;
                cache.remember(track.cache_id, track.file.size(), bpm, key);
                #[cfg(feature = "key-lock")]
                {
                    let source = track.visual.source_key(key);
                    input(&mut |c| c.keys[i] = source);
                }
                refreshed = true;
            }
        }
        let mut next = None;
        let mut current = None;
        let mut quiet = false;
        input(&mut |c| {
            next = c.browser.take(false).1;
            current = c.browser.open.then_some(c.browser.visit);
            quiet = c
                .decks
                .iter()
                .all(|d| d.scrub == 0 && !d.hold && d.usb_audio != crate::stream::State::Seeking);
            if let Some(Command::Choose(load)) = next
                && c.decks[load.deck.index()].playing
            {
                next = Some(Command::Playing(load.deck));
            }
        });
        let moved = matches!(
            next,
            Some(Command::Turn(_) | Command::Back | Command::Overflow)
        );
        if current != dwell.visit || moved {
            browser.list.cancel_child();
            browser.catalog.cancel_warm();
            dwell.visit = current;
            dwell.restart(now());
        }
        if refreshed && current.is_some() && next.is_none() {
            PAGE.signal(browser.view());
        }
        match next {
            Some(Command::Rescan) => return Ok(()),
            Some(action) => {
                let operation = match action {
                    Command::Select | Command::Back if browser.catalog.active => "LIB/FILES",
                    Command::Turn(_) => "LIST",
                    Command::Choose(_) => "LOAD",
                    _ => "FOLDER",
                };
                let mut assigned = None;
                exchange.action.set(operation);
                browser
                    .act_with(
                        &mut volume,
                        action,
                        input,
                        |input, load| {
                            let mut accepted = false;
                            input(&mut |c| {
                                let i = load.deck.index();
                                accepted = load.apply(c);
                                if accepted {
                                    assigned = Some((i, c.decks[i].cue));
                                }
                            });
                            accepted
                        },
                        &mut async |input, vol, check| {
                            if let Some((deck, file, scratch)) = check {
                                let probe = player.check_pair(
                                    vol,
                                    input,
                                    deck.index(),
                                    file,
                                    scratch.trial(),
                                    fm1::time::cycles,
                                );
                                exchange.audio(probe).await
                            } else {
                                exchange
                                    .audio(player.pump_with_demand(
                                        vol,
                                        input,
                                        #[cfg(feature = "usb-queue")]
                                        Some(&exchange.pcm),
                                    ))
                                    .await
                                    .map(|_| None)
                            }
                        },
                    )
                    .await?;
                if let Some((i, revision)) = assigned
                    && let Some(track) = &browser.loaded[i]
                {
                    let cache = &browser.catalog.cache;
                    let (bpm, key) = cache.lookup(track.cache_id, Some(track.file.size()));
                    // Assignment and restore run in one poll. No MIDI
                    // callback can edit the new deck between these steps.
                    let cues =
                        archive
                            .borrow_mut()
                            .attach(i, label.serial.get(), track.fingerprint);
                    #[cfg(feature = "key-lock")]
                    let source = track.visual.source_key(key);
                    input(&mut |controls| {
                        controls.cues[i] = cues;
                        controls.set_bpm(i, track.visual.bpm);
                        controls.estimate_bpm(i, bpm);
                        #[cfg(feature = "key-lock")]
                        {
                            controls.keys[i] = source;
                        }
                    });
                    player.install(
                        i,
                        track.file,
                        revision,
                        [track.visual.bpm == 0, track.visual.key.is_none()],
                    );
                    player.seed(i, bpm, key);
                }
                PAGE.signal(browser.view());
                dwell.restart(now());
                // Yield the drive to the decoders between ANLZ sectors.
                exchange.action.set("ANLZ");
                let result = browser
                    .analyze(&mut volume, &mut async |vol| {
                        exchange
                            .audio(player.pump_with_demand(
                                vol,
                                input,
                                #[cfg(feature = "usb-queue")]
                                Some(&exchange.pcm),
                            ))
                            .await
                            .map(|_| ())
                    })
                    .await;
                match result {
                    Ok(true) => {
                        // Only newly validated detail cursors cross into the
                        // player. They never leave this mount or reach the LCD.
                        for (i, slot) in browser.loaded.iter_mut().enumerate() {
                            if let Some(track) = slot.as_ref()
                                && (1..100_000).contains(&track.visual.bpm)
                            {
                                input(&mut |controls| controls.set_bpm(i, track.visual.bpm));
                            }
                            #[cfg(feature = "key-lock")]
                            if let Some(key) = slot.as_ref().and_then(|track| track.visual.key) {
                                input(&mut |c| c.keys[i] = Some(key));
                            }
                            if let Some(detail) =
                                slot.as_mut().and_then(|track| track.detail.take())
                            {
                                player.attach(i, detail);
                            }
                        }
                        PAGE.signal(browser.view());
                    }
                    Ok(false) => {}
                    Err(error) => return Err(error),
                }
            }
            None if pumped => continue,
            None if quiet && dwell.ready(now()) && player.can_prefetch() => {
                // Bound speculation even in a very large directory. Poll
                // transport, audio, and navigation again after each entry.
                exchange.action.set("PREFETCH");
                let root = browser.catalog.active && browser.catalog.files_selected();
                let more = if browser.catalog.active && !root {
                    browser.catalog.warm_artist(&mut volume).await
                } else {
                    browser.list.warm(&mut volume, root).await
                };
                dwell.spent(more);
                embassy_futures::yield_now().await;
            }
            None => {
                // Only the notification wait is cancellable. Never time
                // out a live sector transfer and then reuse the mount.
                let ms = if browser.loaded.iter().any(Option::is_some) {
                    8
                } else {
                    100
                };
                let _ = with_timeout(Duration::from_millis(ms), WAKE.wait()).await;
            }
        }
    }
}
