//! The only USB0 owner. Keep the radio and the player's recovery chord live
//! during enumeration, disconnect debounce, and asynchronous sector reads.

use super::{
    Browser, Catalog, Command, Dwell, View,
    drive::Label,
    reconnect::{Exchange, ReadBuffer, Recovery, Server, poll_read},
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
use fm1::{
    usb::UsbPort,
    usb_host::{Error as UsbError, Port, StorageHost},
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
/// Inlining both into the same poll exceeds the 48 KiB supervisor stack.
/// The boundary must be on the poll itself, not the future constructor.
#[inline(never)]
fn poll_session<F: Future>(session: Pin<&mut F>, cx: &mut Context<'_>) -> Poll<F::Output> {
    session.poll(cx)
}

/// A new drive starts with no old gestures, file handles, or bookmarks.
/// Poll from startup so a performer can confirm a drive from the decks.
pub(crate) async fn run(port: UsbPort, mut input: impl FnMut(&mut dyn FnMut(&mut Controls))) {
    if fm1::identity::chip_id() != Some(0x6f01) {
        let mut page = View::message("USB host unavailable", "Requires a qualified FM-1");
        page.usb_error = true;
        PAGE.signal(page);
        core::future::pending::<()>().await;
    }
    // SAFETY: This opt-in image requires the BSP's qualified USB host
    // setup. USB0 is exclusive with interrupts masked. RX writes must stay
    // within each 2 KiB arena and EP1 TX within its 68 bytes. Completion
    // and SSYNC must hand the buffers back to CPU0. Reset and disconnect
    // must retire DMA before buffer reuse, including on the loader path.
    let mut host = unsafe { port.into_storage_host() };
    let catalog = storage();
    let mut player = Player::take();
    let mut mount = Recovery::default();
    PAGE.signal(View::message(
        "Waiting for USB",
        "Connect a powered FAT32 stick",
    ));
    loop {
        let started = now();
        let exchange = Exchange::default();
        let result = {
            let mut active = pin!(select(
                serve(&mut host, &exchange, mount.limit()),
                session(&exchange, &mut input, catalog, &mut player),
            ));
            core::future::poll_fn(|cx| poll_session(active.as_mut(), cx)).await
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
        input(&mut |controls| {
            controls.clear_usb();
            let _ = controls.browser.take(true);
        });
        player.clear();
        catalog.clear();
        let incomplete = matches!(exit, Exit::Unreadable) && !exchange.mounted.get();
        if let Some(wait) = mount.retry_mount(incomplete, started, now()) {
            Timer::after_millis(wait).await;
            continue;
        }
        let (title, hint) = match exit {
            Exit::Changed | Exit::Rescan | Exit::Empty => {
                PAGE.signal(View::message(
                    "Waiting for USB",
                    "Connect a powered FAT32 stick",
                ));
                if matches!(exit, Exit::Empty) {
                    Timer::after_millis(400).await;
                }
                continue;
            }
            Exit::Unsupported => ("Unsupported USB device", "One drive, no hub"),
            Exit::Timeout => ("USB drive unavailable", "Check drive and OTG power"),
            Exit::Unreadable => ("Cannot read USB drive", "Check drive and FAT32 format"),
        };
        let mut page = View::message(title, hint);
        page.usb_error = true;
        PAGE.signal(page);
        Timer::after_millis(1200).await;
    }
}

/// A spent connection never returns to the live path. An idle empty
/// socket is ordinary at boot. A changed volume starts a fresh library.
#[derive(Clone, Copy, Debug)]
enum Exit {
    Empty,
    Changed,
    Rescan,
    Unreadable,
    Unsupported,
    Timeout,
}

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
    exchange: &Exchange,
    server: &mut Server,
    recovery: &mut Recovery,
    started: &mut u64,
) -> Result<Exit, UsbError> {
    let deadline = Instant::from_millis(recovery.deadline(*started));
    let bus = usb::BusState::new();
    let device = before(deadline, usb::enumerate(port, &bus)).await?;
    let mut drive = before(deadline, device.open()).await?;
    // Keep all nine sectors in this connection's future. A dropped
    // connection takes every cache tag with it, even on cancellation.
    let mut buffer = ReadBuffer::new();
    if !before(
        deadline,
        server.attach(exchange, &mut drive, &mut buffer.sectors[0]),
    )
    .await?
    {
        return Ok(Exit::Changed);
    }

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
        if with_timeout(Duration::from_millis(100), server.requested(exchange))
            .await
            .is_err()
        {
            continue;
        }
        *started = now();
        // The BSP bounds individual packets. Bound the entire sector too,
        // including status, so a slow command leaves time to re-enumerate.
        let limit = recovery
            .deadline(*started)
            .min(started.saturating_add(1200));
        before(
            Instant::from_millis(limit),
            server.transfer(exchange, &mut buffer, async |lba, sectors| {
                let audio = exchange.action.get() == "AUDIO";
                let mut read = pin!(drive.read(lba, sectors));
                core::future::poll_fn(|cx| poll_read(read.as_mut(), cx, audio, fm1::time::cycles))
                    .await
            }),
        )
        .await?;
        recovery.recovered();
    }
}

/// Keep a failed LBA, the medium fingerprint and one absolute deadline
/// across failed probes. Repeating a READ is safe. Nothing here can send
/// a write, interpret a browser gesture, or advance a decoder.
async fn serve(host: &mut StorageHost, exchange: &Exchange, mount_limit: Option<u64>) -> Exit {
    // A boot failure may require a whole new logical mount. Replacing
    // its exchange must not buy another eight seconds. A healthy initial
    // library scan has no arbitrary total time limit.
    let mount_expired = async {
        if let Some(until) = mount_limit {
            Timer::at(Instant::from_millis(until)).await;
            if !exchange.mounted.get() {
                return Exit::Unreadable;
            }
        }
        core::future::pending().await
    };
    match select(mount_expired, physical(host, exchange)).await {
        Either::First(exit) | Either::Second(exit) => exit,
    }
}

async fn physical(host: &mut StorageHost, exchange: &Exchange) -> Exit {
    let mut server = Server::default();
    let mut recovery = Recovery::default();
    loop {
        let mut started = now();
        let error = {
            let port = host.embassy_port();
            match connection(&port, exchange, &mut server, &mut recovery, &mut started).await {
                Ok(exit) => return exit,
                Err(UsbError::Transfer) => port.last_error().unwrap_or(UsbError::Transfer),
                Err(other) => other,
            }
        };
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
        Timer::after_millis(ms).await;
        if now() >= recovery.deadline(started) {
            return terminal;
        }
    }
}

async fn session(
    exchange: &Exchange,
    input: &mut impl FnMut(&mut dyn FnMut(&mut Controls)),
    catalog: &mut Catalog,
    player: &mut Player<'_>,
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
        let pumped = player.pump(&mut volume, input).await?;
        // Move changes into the index before another LOAD can replace
        // either path. No path scan or index lookup on ordinary packets.
        let mut refreshed = false;
        for (i, slot) in browser.loaded.iter().enumerate() {
            if let Some((bpm, key)) = player.take_estimate(i)
                && let Some(track) = slot
            {
                let cache = &mut browser.catalog.cache;
                cache.remember(
                    super::cache::Cache::id(&track.path),
                    track.file.size(),
                    bpm,
                    key,
                );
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
                        &mut async |input, vol| {
                            exchange.audio(player.pump(vol, input)).await.map(|_| ())
                        },
                    )
                    .await?;
                if let Some((i, revision)) = assigned
                    && let Some(track) = &browser.loaded[i]
                {
                    let cache = &browser.catalog.cache;
                    let (bpm, key) = cache.lookup(
                        super::cache::Cache::id(&track.path),
                        Some(track.file.size()),
                    );
                    input(&mut |controls| {
                        controls.set_bpm(i, track.visual.bpm);
                        controls.estimate_bpm(i, bpm);
                    });
                    player.install(
                        i,
                        track.file,
                        revision,
                        [track.visual.bpm == 0, track.visual.key.is_empty()],
                    );
                    player.seed(i, bpm, key);
                }
                PAGE.signal(browser.view());
                dwell.restart(now());
                // Yield the drive to the decoders between ANLZ sectors.
                exchange.action.set("ANLZ");
                let result = browser
                    .analyze(&mut volume, &mut async |vol| {
                        exchange.audio(player.pump(vol, input)).await.map(|_| ())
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
