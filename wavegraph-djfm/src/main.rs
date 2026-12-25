//! DJFM mixes two USB streams or, in the standalone build, two demo records.
//! The mixer advances both records and applies effects in 128-frame blocks.
//! The panel displays the positions accepted by the DAC refill task.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(all(target_os = "none", feature = "bench", feature = "browser"))]
compile_error!("USB0 cannot be a MIDI device and storage host in the same firmware");

mod audio;
#[cfg(all(feature = "bench", any(target_os = "none", test)))]
mod bench;
#[cfg(feature = "browser")]
mod browser;
mod controls;
#[cfg(target_os = "none")]
mod firmware;
#[cfg(feature = "hercules")]
mod hercules;
#[cfg(not(target_os = "none"))]
mod preview;
#[cfg(feature = "hercules")]
mod radio;
mod screen;
#[cfg(feature = "hercules")]
mod session;
#[cfg(feature = "browser")]
mod startup;
#[cfg(feature = "browser")]
mod stream;
mod tracks;

/// Display measurements published after a successful DAC refill.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Status {
    rows: [u16; 2],
    levels: [[u8; 2]; 2],
    xruns: u32,
    /// Last two missed DAC deadlines on the same 100 Hz clock as the LCD.
    misses: [u32; 2],
    render_us: u32,
    fps: u16,
    #[cfg(feature = "hercules")]
    positions: [u64; 2],
    #[cfg(feature = "hercules")]
    link: radio::LinkState,
    #[cfg(feature = "hercules")]
    peer: Option<radio::PeerName>,
    ticks: u32,
    #[cfg(feature = "hercules")]
    rx: u32,
    #[cfg(feature = "hercules")]
    gaps: u32,
    #[cfg(feature = "hercules")]
    tx: u32,
    #[cfg(feature = "browser")]
    midi: [[u8; 3]; 3],
    #[cfg(feature = "browser")]
    splash: Option<u16>,
    #[cfg(feature = "browser")]
    usb_fault: [u8; 32],
    #[cfg(feature = "browser")]
    starvation: u32,
    #[cfg(feature = "browser")]
    elapsed: [u32; 2],
}

/// Consecutive detents double the gated interval from 1/8 to two beats.
fn division(index: u8) -> wavegraph_fx::BeatDivision {
    wavegraph_fx::BeatDivision::from_index([1, 3, 5, 8, 10][usize::from(index.min(4))])
        .expect("supported beat division")
}

#[cfg(not(target_os = "none"))]
fn main() -> std::io::Result<()> {
    preview::run()
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    #[cfg(feature = "bench")]
    bench::quiesce_on_fault();
    wavegraph_fm1_core::peer::download()
}
