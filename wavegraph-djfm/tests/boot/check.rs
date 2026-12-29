//! Boot the linked browser image with automatic USB detection enabled.
//! A zero chip ID bypasses both decoders and can hide a SOFT0 stack overflow.
//! This checks startup without media. It does not exercise transfers or BLE.

use fm1_soc::machine::{Machine, Options};
use std::{env, fs};

fn main() {
    // The app-only image omits the 0x120 bytes preceding the entry point.
    // Restore that offset so absolute flash references point into the image.
    let image = env::args_os().nth(1).expect("path to wavegraph-djfm.bin");
    let mut xip = vec![0; 0x120];
    xip.extend(fs::read(image).expect("browser image"));
    let options = Options {
        strict: true,
        lcd_timed: true,
        ..Options::default()
    };
    let mut machine = Machine::from_image(xip, fm1_soc::XIP_BASE + 0x120, &options);

    // Read the player's stack reservations from this image's linked ELF.
    // A sampled SP below their floor is a definite failure. Sampling cannot
    // prove a bound for shorter calls or for every interrupt interleaving.
    let floor = env::args().nth(2).expect("linked CPU0 stack floor in hex");
    let floor = u32::from_str_radix(&floor, 16).expect("invalid stack floor");
    assert!((0x01c0_0000..0x01c7_c000).contains(&floor));
    let mut lowest = u32::MAX;
    let mut qualified = false;
    let mut splash = None;
    while machine.soc.periph.ms() < 2200 {
        machine.run(256).expect("strict FM-1 execution");
        machine.soc.periph.audio.clear();
        if !qualified {
            qualified =
                machine.soc.unknown_accesses().iter().any(|access| {
                    access.addr == 0x10200 && !access.is_write && access.value == 0x6f01
                });
        }
        if qualified && !machine.cpu.user {
            lowest = lowest.min(machine.cpu.sp);
            assert!(lowest >= floor, "CPU0 SSP {lowest:#x} below {floor:#x}");
        }

        // A single successful LCD flush also occurs in a broken build.
        // Require changed pixels after the splash has given way to setup.
        if splash.is_none() && machine.soc.periph.ms() >= 1000 {
            assert!(machine.soc.lcd.revision > 0, "no splash");
            splash = Some(machine.soc.lcd.fb.to_vec());
        }
    }
    assert!(qualified, "USB qualification skipped");
    assert!(
        machine.soc.usb.probe_reads > 100,
        "USB probe did not stay active"
    );
    assert_eq!(machine.soc.usb.sie_accesses, 0, "SIE active on empty port");
    assert!(lowest < 0x01c7_c000, "no supervisor stack samples");
    assert!(
        splash.unwrap() != machine.soc.lcd.fb[..],
        "LCD stuck on splash"
    );
    println!("Lowest sampled CPU0 SSP {lowest:#x}, floor {floor:#x}");
}
