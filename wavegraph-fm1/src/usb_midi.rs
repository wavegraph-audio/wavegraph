//! Hardware assumptions for enabling USB MIDI and stereo capture on the FM-1.

use crate::usb_fault::{BYTES, MAGIC, encode, message};
use core::fmt::Write as _;
use fm1::{
    Board,
    display::SpiClock,
    time::{Timers, cycles},
    usb_midi::{self, CaptureBuffer, CaptureWriter, Identity, MidiDevice, UsbPort},
};
use fm1_graphics::{TextGrid, palette};
use static_cell::ConstStaticCell;

const WRITING: u32 = u32::from_le_bytes(*b"WUP1");
const COMMITTED: u32 = u32::from_le_bytes(MAGIC);

unsafe extern "C" {
    // These two leaf routines mask their offsets to the 16 aligned words of
    // the linker-reserved slot. No Rust reference addresses that storage.
    fn wavegraph_fault_read(offset: u32) -> u32;
    fn wavegraph_fault_write(offset: u32, value: u32);
    fn fm1_cli();
}

use crate::simd::measured_revision;

/// Save the first terminal copy fault using only CPU0 and reserved SRAM.
/// The BSP’s explicit fault path quarantines the engine and withdraws D+ first.
pub(super) fn save_copy_fault() {
    if fm1::identity::core_id() != Some(0) {
        return;
    }
    let Some(fault) = usb_midi::copy_fault() else {
        return;
    };
    // SAFETY: the caller is the terminal CPU0 panic path, the BSP has
    // poisoned its sole copy engine and detached USB. Mask CPU0 interrupts
    // and hold CPU1 before waiting. Neither operation submits a DMA task.
    unsafe {
        fm1_cli();
        fm1::cpu1::stop();
    }
    persist_copy_fault(fault);
    // No loader or CRT may reuse this RAM while the last task is outstanding.
    // On this exclusive engine DONE is cleared before each submission. A
    // late completion can release the wait. A stuck or errored engine stays
    // parked, with the record and every possible DMA target still reserved.
    while !usb_midi::copy_fault_status().is_some_and(|status| status.completed) {
        core::hint::spin_loop();
    }
}

fn persist_copy_fault(fault: usb_midi::CopyFault) {
    let mut text = heapless::String::<55>::new();
    if write!(text.as_mut_view(), "{fault}").is_err() {
        return;
    }
    let Some(bytes) = encode(&text) else { return };
    // SAFETY: the sole CPU0 copy driver is terminating. Its descriptor and
    // every endpoint address are disjoint from the fixed crash slot. No
    // handler, DMA transfer, or CPU1 task owns that slot. This argument
    // assumes the board-level bus confinement contract still holds. Each assembly
    // store is bounded and ordered. A reset midway preserves an incomplete
    // marker. Only a fully written payload and CRC receive the commit word.
    unsafe {
        wavegraph_fault_write(0, WRITING);
        for (offset, &word) in (4u32..64).step_by(4).zip(&bytes.as_chunks::<4>().0[1..]) {
            wavegraph_fault_write(offset, u32::from_le_bytes(word));
        }
        wavegraph_fault_write(0, COMMITTED);
    }
}

/// A powered restart displays a recorded fault before USB can attach again.
/// Returning the board continues normal initialization on a clean boot.
pub(super) fn recover(mut board: Board, id: Identity) -> Board {
    if !measured_revision() {
        return board;
    }
    // SAFETY: Board establishes the FM-1 map and unique CPU0 startup. The
    // slot is outside initialized Rust allocations, both stacks, and the
    // bootloader mailbox. Read cold SRAM as arbitrary machine words through
    // the assembly shim. A marker, length, ASCII and checksum are validated
    // before interpreting any of it. A record can grant no memory access.
    let marker = unsafe { wavegraph_fault_read(0) };
    if marker != COMMITTED && marker != WRITING {
        return board;
    }
    let mut bytes = [0; BYTES];
    for (offset, word) in (0u32..64).step_by(4).zip(bytes.as_chunks_mut::<4>().0) {
        // SAFETY: same reserved slot and CPU0 ownership as the marker read.
        *word = unsafe { wavegraph_fault_read(offset) }.to_le_bytes();
    }
    // The checked path explicitly detaches a possibly active
    // loader connection. Keep all copy/endpoint storage untouched this boot.
    let _ = board
        .take_usb()
        .expect("one recovery port")
        .try_into_midi(id);
    let Ok(mut lcd) = board.display.init_with_clock(SpiClock::Div1) else {
        wavegraph_fm1_core::peer::download()
    };
    let mut grid = TextGrid::new();
    grid.text(0, 0, "WAVEGRAPH USB FAULT", palette::RED);
    if let Some(reason) = message(&bytes) {
        for (row, chunk) in reason.as_bytes().chunks(20).enumerate() {
            grid.text(0, row + 3, chunk, palette::WHITE);
        }
    } else {
        grid.text(0, 3, "DAMAGED FAULT RECORD", palette::RED);
    }
    grid.text(0, 10, "PHOTO THEN HOLD PLAY", palette::CYAN);
    grid.text(0, 11, "2S TO CLEAR AND EXIT", palette::CYAN);
    if lcd.fill_rect(0, 0, 240, 240, 0).is_err() || grid.paint(&mut lcd).is_err() {
        wavegraph_fm1_core::peer::download()
    }
    let mut since = None;
    loop {
        if board.panel.button().is_pressed() {
            let now = cycles();
            if now.wrapping_sub(*since.get_or_insert(now)) >= 2 * Timers::CRYSTAL_HZ {
                // SAFETY: the operator acknowledged this CPU0-owned record.
                // The checked recovery path has submitted no copy jobs.
                unsafe { wavegraph_fault_write(0, 0) };
                wavegraph_fm1_core::peer::download()
            }
        } else {
            since = None;
        }
    }
}

/// Board-specific entry point for music tasks. The only input that can move
/// into the controller is the unique non-Send CPU0 peripheral token.
pub(super) fn start(
    port: UsbPort,
    identity: Identity,
) -> (Option<MidiDevice>, Option<CaptureWriter>) {
    if !measured_revision() {
        return (port.try_into_midi(identity).ok(), None);
    }

    static FIFO: ConstStaticCell<CaptureBuffer> = ConstStaticCell::new(CaptureBuffer::new());
    // SAFETY: WaveGraph runs under a trusted FM-1 loader. On the supported
    // 0x6f01 profile it dedicates the idle WL82 copy engine and IRQ to this
    // BSP for the entire boot. CPU1 runs only the DSP worker; ALNK and SPI
    // use independent engines. USB owns its permanent endpoint storage even
    // when two hardware agents see different bytes of one packet. No host
    // length or byte chooses an address or enlarges a copy. EP4 IN reads only
    // its permanent 192-byte arena. The engine retires capture copies of up
    // to 184 bytes, including across suspend, reset and loader handoff.
    // EP4 RX retains its guarded receive arena.
    // Silicon assumptions: USB0 stays inside its arenas even for rejected
    // packets, reset and reconnect. Fresh copy DONE plus SSYNC retires every
    // descriptor/staging access. The loader must quiesce both masters before
    // a warm boot reuses RAM. The chip ID selects this hardware profile.
    // The watermark, identity and intact guards do not prove those premises.
    // See the firmware README, USB MIDI errata, for witnesses and falsifiers.
    let (device, writer) = unsafe { port.into_midi_with_audio_capture(identity, FIFO.take()) };
    (Some(device), Some(writer))
}
