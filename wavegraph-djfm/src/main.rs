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
#[cfg(feature = "key-lock")]
mod key_lock;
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

/// Display measurements published after each DAC refill attempt.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Status {
    rows: [u16; 2],
    levels: [[u8; 2]; 2],
    xruns: u32,
    /// Last two output blocks with a dropout on the LCD's 100 Hz clock.
    misses: [u32; 2],
    render_us: u32,
    fps: u16,
    #[cfg(feature = "hercules")]
    positions: [u64; 2],
    #[cfg(feature = "hercules")]
    revisions: [u8; 2],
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
    packet_aes: radio::PacketAes,
    #[cfg(feature = "key-lock")]
    key_fault: bool,
    /// Which decks supplied processed audio on this DAC refill.
    #[cfg(feature = "key-lock")]
    locked: [bool; 2],
    /// Analysis, phase tracking, inverse, and overlap on the peak block.
    #[cfg(feature = "key-lock")]
    lock_us: [u16; 4],
    #[cfg(feature = "browser")]
    splash: Option<u16>,
    #[cfg(feature = "browser")]
    usb_fault: [u8; 32],
    #[cfg(feature = "browser")]
    starvation: u32,
    /// Source audio ahead of each needle at its current rate, measured by Draw.
    #[cfg(feature = "browser")]
    buffer_ms: [u16; 2],
    #[cfg(feature = "browser")]
    supply_ms: [[u16; 2]; 2],
    /// Decoder and exported waveform coverage for each deck on HOME.
    #[cfg(feature = "browser")]
    sources: [[u8; 2]; 2],
    #[cfg(feature = "browser")]
    elapsed: [u32; 2],
}

impl Status {
    fn has_dropout(&self) -> bool {
        #[cfg(feature = "browser")]
        if self.starvation != 0 {
            return true;
        }
        self.xruns != 0
    }

    /// A missed deadline increments XR. Only a block that reached the DAC
    /// can contribute to BUF, once per deck that ran out of decoded samples.
    /// The warning lamp counts affected output blocks, even when both
    /// decks starve together or a DMA gap accompanies the same refill.
    #[cfg(any(target_os = "none", test))]
    fn refill(&mut self, dma_gap: bool, accepted: Option<&Self>, now: u32) {
        let missed = dma_gap || accepted.is_none();
        #[cfg(feature = "browser")]
        let starved = accepted.map_or(0, |b| b.starvation);
        #[cfg(not(feature = "browser"))]
        let starved = 0;

        if missed || starved != 0 {
            // A first dropout, even at tick zero, needs an earlier tick
            // outside the red window. Keep both times modulo the clock.
            let previous = if self.has_dropout() {
                self.misses[1]
            } else {
                now.wrapping_sub(fm1::time::Timers::TICK_HZ)
            };
            self.misses = [previous, now];
            self.xruns = self.xruns.saturating_add(u32::from(missed));
        }

        if let Some(done) = accepted {
            #[cfg(feature = "key-lock")]
            {
                self.locked = done.locked;
            }
            self.rows = done.rows;
            self.levels = done.levels;
            #[cfg(feature = "hercules")]
            {
                self.positions = done.positions;
                self.revisions = done.revisions;
            }
            #[cfg(feature = "browser")]
            {
                self.splash = done.splash;
                self.elapsed = done.elapsed;
                self.starvation = self.starvation.saturating_add(starved);
            }
        }
    }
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
