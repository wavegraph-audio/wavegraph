//! One terminal handoff per boot. Service owns the host session and flash.
//! Only the higher-priority ALNK0 handler can stop issuing render jobs and
//! release its DAC stream. Neither task waits while holding a shared lock.

use crate::audio::Block;
use core::sync::atomic::{AtomicBool, Ordering};
use fm1::{
    Board, Cpu0,
    power::Power,
    storage::StoragePort,
    time::{Timers, cycles},
    usb_midi::{MidiDevice, update::FirmwareUpdate},
};
use fm1_audio::{MasterLevel, Output};
use wavegraph_fm1_core::Driver;

static STOP: AtomicBool = AtomicBool::new(false);
static IDLE: AtomicBool = AtomicBool::new(false);

/// Drain the last CPU1 job. A pending job needs another interrupt, so
/// acknowledge this half with silence until the mailbox returns to CPU0.
pub(super) fn stopping(driver: &mut Driver<Block, ()>, output: &mut Option<Output>) -> bool {
    if !STOP.load(Ordering::Acquire) {
        return false;
    }
    if driver.park() {
        // Dropping the stream stops ALNK0 before Service can enter flash.
        drop(output.take());
        IDLE.store(true, Ordering::Release);
    } else if let Some(dac) = output {
        let _ = dac.render(MasterLevel::MIN, |_| {});
    }
    true
}

pub(super) struct Installer {
    flash: Cpu0<StoragePort>,
    power: Cpu0<Power>,
}

impl Installer {
    pub(super) fn new(board: &Board) -> Self {
        Self {
            flash: board.take_storage().expect("one flash owner").into(),
            power: board.take_power().expect("one power controller").into(),
        }
    }

    /// A failed handoff restarts the installed player. The radio and
    /// audio stream have no in-place restart path after shutdown.
    #[inline(never)]
    pub(super) fn run(&mut self, mut device: MidiDevice, mut update: FirmwareUpdate) -> ! {
        let session = device.session();
        STOP.store(true, Ordering::Release);
        let start = cycles();
        while cycles().wrapping_sub(start) < Timers::CRYSTAL_HZ {
            if device.poll_for_disconnect() || session.is_none() || device.session() != session {
                break;
            }
            if IDLE.load(Ordering::Acquire) {
                // SAFETY: In the Hub image START authorizes this USB host.
                // CPU0 owns USB0 and NOR. Radio service has stopped, ALNK0
                // has dropped its stream, and SPI1 and USB DMA use SRAM.
                // CPU1 polls the BSP storage checkpoint between jobs. Only
                // the BSP controls its hold and debug state. The runtime
                // initializes the RAM driver and reserves the reset mailbox.
                // The stock app and storage end below 0xe0000..0xe5000.
                let _ = unsafe { update.install(&mut device, &mut self.flash, || {}) };
                break;
            }
        }
        drop(device);
        self.power.reboot()
    }
}
