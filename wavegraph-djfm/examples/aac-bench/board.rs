use super::{Buffers, Report, TOLERANCE, measure};
use core::num::NonZeroU32;
use fm1::embedded_hal::{delay::DelayNs, digital::OutputPin};
use fm1::{Board, display::SpiClock, enter_download_mode, entry, fft::Storage, time::Timers};
use fm1_graphics::{TextGrid, palette};
use static_cell::ConstStaticCell;
use wavegraph_aac::AacStreamDecoder;
use wavegraph_fft::FftDirection;
use wavegraph_fm1_core::{OUTPUT_FRAMES, Render, dsp_worker, fft::Fm1Engine};
use wavegraph_mp3::Mp3FrameDecoder;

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

// Enforce the target layout budget separately from the fixture's PCM
// references, the two output planes, and the driver's DMA storage.
const _: () = assert!(size_of::<AacStreamDecoder>() <= 7 * 1024);
const _: () = assert!(size_of::<AacStreamDecoder>() <= size_of::<Mp3FrameDecoder>());

fn benchmark(board: &Board) -> Result<Report, &'static str> {
    // Two signed words per complex sample. Reuse the larger workspace
    // for both transform lengths, one channel at a time.
    static DMA: Storage<1024> = Storage::new();
    static BUFFERS: ConstStaticCell<Buffers> = ConstStaticCell::new(Buffers::new());
    static DECODER: ConstStaticCell<wavegraph_codec::Result<AacStreamDecoder>> =
        ConstStaticCell::new(AacStreamDecoder::from_adts(44_100, 2));

    let decoder = DECODER.take().as_mut().map_err(|_| "AAC CONFIG")?;
    let driver = board.take_fft(&DMA).map_err(|_| "FFT CLAIM")?;
    let polls = NonZeroU32::new(10_000).ok_or("POLL BUDGET")?;
    let engine = Fm1Engine::new(driver, polls);
    let long = engine
        .plan_complex(512, FftDirection::Forward)
        .map_err(|_| "FFT 512 PLAN")?;
    let short = engine
        .plan_complex(64, FftDirection::Forward)
        .map_err(|_| "FFT 64 PLAN")?;

    measure(
        decoder,
        BUFFERS.take(),
        engine,
        [long, short],
        fm1::time::cycles,
        9,
    )
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Round only for the ppm display. PASS uses the original finite error."
)]
fn display(grid: &mut TextGrid, report: Report) {
    // TIMER4 counts the 24 MHz crystal. Each row measures a complete
    // stereo access unit, including all sixteen FFTs for short windows.
    const TICKS_PER_US: u32 = Timers::CRYSTAL_HZ / 1_000_000;
    let [sw, hw, mixed] = report.times;
    let rows = [
        ("SW512", sw[0]),
        ("HW512", hw[0]),
        ("SW64", sw[1]),
        ("HW64", hw[1]),
        ("ALLSW", sw[2]),
        ("ALLHW", hw[2]),
        ("MIXED", mixed[2]),
    ];
    grid.text(0, 2, "MODE  MEAN US MAX US", palette::CYAN);
    for ((label, time), row) in rows.into_iter().zip(3..) {
        grid.text(0, row, label, palette::WHITE);
        grid.number(6, row, 6, time.mean() / TICKS_PER_US, palette::GREEN);
        grid.number(13, row, 7, time.peak / TICKS_PER_US, palette::WHITE);
    }
    let ppm = (report.peak_error * 1_000_000.0 + 0.5) as u32;
    grid.text(0, 10, "ERR PPM", palette::WHITE);
    grid.number(10, 10, 10, ppm, palette::WHITE);
    grid.text(0, 11, "HW JOBS", palette::WHITE);
    grid.number(13, 11, 7, report.jobs, palette::WHITE);
    let bytes = u32::try_from(size_of::<AacStreamDecoder>()).expect("decoder size");
    grid.text(0, 12, "STREAM B", palette::WHITE);
    grid.text(9, 13, "20K SHARED", palette::MUTED);
    grid.number(13, 12, 7, bytes, palette::WHITE);
    if report.peak_error <= TOLERANCE {
        grid.text(0, 13, "PCM PASS", palette::GREEN);
    } else {
        grid.text(0, 13, "PCM FAIL", palette::RED);
    }
}

entry!(run);

fn run(mut board: Board) -> ! {
    let result = benchmark(&board);
    let mut grid = TextGrid::new();
    grid.invalidate();
    grid.text(0, 0, "AAC MEM 44100 STEREO", palette::WHITE);
    grid.text(0, 1, "1024 FRAMES / PACKET", palette::MUTED);
    match result {
        Ok(report) => display(&mut grid, report),
        Err(message) => grid.text(0, 3, message, palette::RED),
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
