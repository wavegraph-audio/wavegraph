use super::{CASES, Work};
use fm1::embedded_hal::{delay::DelayNs, digital::OutputPin};
use fm1::{Board, display::SpiClock, enter_download_mode, entry, time::Timers};
use fm1_graphics::{TextGrid, palette};
use static_cell::ConstStaticCell;
use wavegraph_fm1_core::{OUTPUT_FRAMES, Render, dsp_worker};

// The shared runtime links a CPU1 entry even though this CPU0-only
// benchmark never releases the worker or starts the DAC.
dsp_worker!(static DSP: Silence);

struct Silence;

impl Render for Silence {
    type Block = [i32; OUTPUT_FRAMES];

    fn render(&mut self, _: u64, out: &mut Self::Block) {
        out.fill(0);
    }
}

entry!(run);

fn run(mut board: Board) -> ! {
    static WORK: ConstStaticCell<Work> = ConstStaticCell::new(Work::new());
    let work = WORK.take();
    let mut grid = TextGrid::new();
    grid.invalidate();
    grid.text(0, 0, "CODECS", palette::WHITE);
    grid.text(
        7,
        0,
        option_env!("CODEC_LABEL").unwrap_or("LOCAL"),
        palette::CYAN,
    );
    grid.text(0, 1, "STEREO 44100 HZ", palette::MUTED);
    grid.text(0, 2, "CASE   MEAN US   MAX", palette::CYAN);

    // Draw after the final packet to exclude SPI traffic from every run.
    let mut ok = true;
    for (case, row) in CASES.iter().zip(3..) {
        grid.text(0, row, case.label, palette::WHITE);
        if let Some(times) = work.measure(case) {
            // TIMER4 counts the 24 MHz crystal, independent of the CPU clock.
            const TICKS_PER_US: u32 = Timers::CRYSTAL_HZ / 1_000_000;
            grid.number(6, row, 6, times.mean() / TICKS_PER_US, palette::GREEN);
            grid.number(13, row, 7, times.peak / TICKS_PER_US, palette::WHITE);
        } else {
            ok = false;
            grid.text(7, row, "FAIL", palette::RED);
        }
    }
    grid.text(0, 11, "MP3 1152  FLAC 4096", palette::MUTED);
    if ok {
        grid.text(0, 12, "PCM PASS", palette::GREEN);
        let mode = if work.compact == Some(true) {
            "MP3 SMALL"
        } else {
            "MP3 FULL"
        };
        grid.text(10, 12, mode, palette::WHITE);
    } else {
        grid.text(0, 12, "CHECK FAILED", palette::RED);
    }
    grid.text(0, 14, "PLAY TO EXIT", palette::CYAN);
    let mut lcd = board.display.init_with_clock(SpiClock::Div1).expect("LCD");
    grid.paint(&mut lcd).expect("timings");
    lcd.flush().expect("LCD transfer");

    // PLAY is the only active control. Poll slowly enough to leave its
    // label lit between samples on the shared LED and switch line.
    let Ok(()) = board.panel.led().set_high();
    while !board.panel.button().is_pressed() {
        board.timers.delay_ms(10);
    }
    enter_download_mode()
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    enter_download_mode()
}
