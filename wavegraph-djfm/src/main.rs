//! DJFM is an FM-1 performance experiment with two self-contained records.
//! CPU1 advances the records, applies effects, and mixes each 128-frame block.
//! CPU0 passes controls into that block and displays the accepted positions.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

mod audio;
#[cfg(all(feature = "bench", any(target_os = "none", test)))]
mod bench;
mod controls;
#[cfg(target_os = "none")]
mod firmware;
#[cfg(not(target_os = "none"))]
mod preview;
mod screen;
mod tracks;

/// Display measurements published after a successful DAC refill.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Status {
    rows: [u16; 2],
    levels: [[u8; 2]; 2],
    xruns: u32,
    render_us: u32,
    fps: u16,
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
