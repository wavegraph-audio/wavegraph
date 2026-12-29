//! Exercise the two bundled records through the FM-1 emulator's panel, DAC,
//! and LCD. This checks the raw image used by the web player on the native
//! emulator. It does not measure WebAssembly speed or browser audio timing.

use fm1_soc::machine::{Machine, Options};
use std::{env, fs};

fn advance(machine: &mut Machine, until_ms: u64) {
    machine.soc.periph.audio.clear();
    while machine.soc.periph.ms() < until_ms {
        machine.run(4096).expect("strict FM-1 execution");
    }
}

// Check a quarter second after each transition has settled. The DAC runs
// even with both decks paused. Missing DMA blocks must not pass as silence.
fn check_audio(machine: &Machine, playing: bool) {
    let (frames, tail) = machine.soc.periph.audio.as_chunks::<2>();
    assert!(tail.is_empty(), "partial stereo frame");
    // About 11,025 frames at 44.1 kHz, delivered in whole DMA blocks.
    assert!(
        (10_000..12_000).contains(&frames.len()),
        "received {} frames",
        frames.len()
    );
    if playing {
        for channel in 0..2 {
            // Require sustained signal on both channels, beyond a click
            // at PLAY or a few low bits of output noise.
            let audible = frames
                .iter()
                .filter(|f| f[channel].unsigned_abs() > 128)
                .count();
            assert!(
                audible > frames.len() / 8,
                "quiet channel {channel} during PLAY"
            );
        }
    } else {
        assert!(frames.iter().all(|f| *f == [0, 0]), "audio while paused");
    }
}

// Take the two 72-pixel waveform lanes below the mixer. A moving meter,
// title, or clock elsewhere on the 240 x 240 display cannot satisfy this.
fn lanes(machine: &Machine) -> [Vec<u16>; 2] {
    let lcd = &machine.soc.lcd;
    assert!(lcd.display_on, "LCD is off");
    assert_eq!(lcd.fb.len(), 240 * 240);
    let (rows, _) = lcd.fb.as_chunks::<240>();
    [48, 120].map(|x| {
        let lane: Vec<_> = rows[100..]
            .iter()
            .flat_map(|row| row[x..x + 72].iter().copied())
            .collect();
        // An axis and playhead alone occupy fewer than 300 pixels.
        assert!(
            lane.iter().filter(|&&pixel| pixel != 0).count() > 1000,
            "empty lane at x={x}"
        );
        lane
    })
}

fn main() {
    // Match the raw image mapping used by the Pages worker.
    let image = env::args_os()
        .nth(1)
        .expect("path to demo wavegraph-djfm.bin");
    let mut xip = vec![0; 0x120];
    xip.extend(fs::read(image).expect("standalone demo image"));
    let options = Options {
        strict: true,
        lcd_timed: true,
        ..Options::default()
    };
    let mut machine = Machine::from_image(xip, fm1_soc::XIP_BASE + 0x120, &options);
    fm1_soc::script::queue(
        &mut machine.soc,
        "1000:PLAY,1120:PLAY^,2200:PLAY,2320:PLAY^",
    );

    advance(&mut machine, 750);
    advance(&mut machine, 1000);
    check_audio(&machine, false);
    let [mut a, b] = lanes(&machine);
    advance(&mut machine, 1250);
    for ms in [1500, 1750] {
        advance(&mut machine, ms);
        check_audio(&machine, true);
        let [next, idle] = lanes(&machine);
        assert!(idle == b, "paused B moved at {ms} ms");
        assert_eq!(next.len(), a.len());
        let changed = next.iter().zip(&a).filter(|(old, new)| old != new).count();
        assert!(changed > 500, "only {changed} pixels moved on A at {ms} ms");
        a = next;
    }
    advance(&mut machine, 2500);
    let paused = lanes(&machine);
    advance(&mut machine, 2750);
    check_audio(&machine, false);
    assert!(lanes(&machine) == paused, "waveforms moved after pause");
}
