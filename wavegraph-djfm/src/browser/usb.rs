//! The only USB0 owner. Keep the radio and the player's recovery chord live
//! during enumeration, disconnect debounce, and asynchronous sector reads.

use super::{Browser, Catalog, Command, View};
use crate::{controls::Controls, stream::Player};
use core::fmt::Write as _;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, Timer, with_timeout};
use fm1::{
    usb::UsbPort,
    usb_host::{Error as UsbError, StorageHost},
};
use fm1_fat32::{Error, Volume, usb};

/// The display task retains this line across remounts. Do not mutate the
/// drive to diagnose a failed read, or hold references to its old port.
pub(crate) static FAILURE: Signal<CriticalSectionRawMutex, [u8; 32]> = Signal::new();

fn record(action: &str, error: &Error<UsbError>, cause: Option<UsbError>) {
    let mut line = heapless::String::<64>::new();
    let _ = write!(line, "USB {action} ");
    match error {
        Error::Device(device) => {
            // A generic pipe transfer may hide a hardware timeout. Only
            // consult the previous low-level error for that specific case.
            let detail = match device {
                UsbError::Transfer => cause.unwrap_or(*device),
                other => *other,
            };
            match detail {
                UsbError::PacketTimeout { packet, status } => {
                    let _ = write!(line, "TO {status:02X} {packet}");
                }
                UsbError::RegisterTimeout { register, write } => {
                    let op = if write { "WR" } else { "RD" };
                    let _ = write!(line, "REG {op} {register:02X}");
                }
                other => {
                    let _ = write!(line, "{other:?}");
                }
            }
        }
        other => {
            let _ = write!(line, "{other:?}");
        }
    }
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

/// A new drive starts with no old gestures, file handles, or bookmarks.
/// Poll from startup so a performer can confirm a drive from the decks.
pub(crate) async fn run(port: UsbPort, mut input: impl FnMut(&mut dyn FnMut(&mut Controls))) {
    if fm1::identity::chip_id() != Some(0x6f01) {
        PAGE.signal(View::message(
            "USB host unavailable",
            "Requires a qualified FM-1",
        ));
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
    loop {
        let result = session(&mut host, &mut input, catalog, &mut player).await;
        input(&mut |controls| controls.clear_usb());
        player.clear();
        catalog.clear();
        // The session has dropped the disk, bus, pipes, and all file
        // cursors. A retry always starts with a fresh host port.
        let message = match result {
            Ok(()) => {
                PAGE.signal(View::message("Scanning USB", "Looking for a FAT32 drive"));
                continue;
            }
            Err(Error::Device(UsbError::Disconnected)) => {
                ("Waiting for USB", "Connect a powered FAT32 stick")
            }
            Err(Error::Device(UsbError::Unsupported)) => {
                ("Unsupported USB device", "One drive, no hub")
            }
            Err(Error::Device(_)) => ("USB read failed", "Check drive and OTG power"),
            Err(_) => ("Cannot read FAT32", "Check partition and filesystem"),
        };
        PAGE.signal(View::message(message.0, message.1));
        // Avoid a continuously self-waking attach loop on an empty port.
        Timer::after_millis(1200).await;
    }
}

async fn session(
    host: &mut StorageHost,
    input: &mut impl FnMut(&mut dyn FnMut(&mut Controls)),
    catalog: &mut Catalog,
    player: &mut Player<'_>,
) -> Result<(), Error<UsbError>> {
    let port = host.embassy_port();
    let bus = usb::BusState::new();
    let device = usb::enumerate(&port, &bus).await.map_err(Error::Device)?;
    PAGE.signal(View::message("Reading USB", "Opening FAT32 root"));
    let drive = device.open().await.map_err(Error::Device)?;
    let mut volume = Volume::mount(drive).await?;
    let mut browser = Browser::mount(&mut volume, catalog).await?;
    input(&mut |c| {
        let _ = c.browser.take(true);
    });
    PAGE.signal(browser.view());

    loop {
        // A cached page can outlive a physical unplug. Check before using
        // it, and every 100 ms even when the display has returned to MIX.
        if port.disconnected().await {
            return Err(Error::Device(UsbError::Disconnected));
        }
        let pumped = match player.pump(&mut volume, input).await {
            Ok(pumped) => pumped,
            Err(error) => {
                record("AUDIO", &error, port.last_error());
                return Err(error);
            }
        };
        let mut next = None;
        input(&mut |c| {
            next = c.browser.take(false).1;
            if let Some(Command::Choose(load)) = next
                && c.decks[load.deck.index()].playing
            {
                next = Some(Command::Playing(load.deck));
            }
        });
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
                let result = browser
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
                            player.pump(vol, input).await?;
                            Ok(())
                        },
                    )
                    .await;
                if let Err(error) = result {
                    record(operation, &error, port.last_error());
                    return Err(error);
                }
                if let Some((i, revision)) = assigned
                    && let Some(track) = &browser.loaded[i]
                {
                    player.install(
                        i,
                        track.file,
                        revision,
                        track.visual.bpm == 0 || track.visual.key.is_empty(),
                    );
                }
                PAGE.signal(browser.view());
                // Yield the drive to the decoders between ANLZ sectors.
                let result = browser
                    .analyze(&mut volume, &mut async |vol| {
                        player.pump(vol, input).await?;
                        Ok(())
                    })
                    .await;
                match result {
                    Ok(true) => {
                        // Only newly validated detail cursors cross into the
                        // player. They never leave this mount or reach the LCD.
                        for (i, slot) in browser.loaded.iter_mut().enumerate() {
                            if let Some(detail) =
                                slot.as_mut().and_then(|track| track.detail.take())
                            {
                                player.attach(i, detail);
                            }
                        }
                        PAGE.signal(browser.view());
                    }
                    Ok(false) => {}
                    Err(error) => {
                        record("ANLZ", &error, port.last_error());
                        return Err(error);
                    }
                }
            }
            None if pumped => continue,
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
