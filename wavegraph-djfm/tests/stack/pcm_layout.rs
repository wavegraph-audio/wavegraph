//! Check the queued player's linked stack reservations and USB buffers.
//! Read GNU nm's demangled, defined symbols with hexadecimal sizes on stdin.

use std::io;

fn main() {
    let symbols = io::read_to_string(io::stdin()).expect("read nm output");
    let symbol = |suffix: &str| {
        let mut matches = symbols.lines().filter(|row| row.ends_with(suffix));
        let row = matches.next().unwrap_or_else(|| panic!("missing {suffix}"));
        assert!(matches.next().is_none(), "ambiguous {suffix}");
        println!("{row}");
        row
    };

    // Linker boundaries have no size. Match the entire name and use
    // the first field, which is always the symbol address.
    let address = |name: &str| {
        let row = symbol(&format!(" {name}"));
        let value = row.split_ascii_whitespace().next().expect("symbol address");
        u32::from_str_radix(value, 16).expect("hexadecimal address")
    };
    let floor = address("__fm1_cpu0_stack_floor");
    let gap = floor
        .checked_sub(address("__cpu1_ustack_top"))
        .expect("CPU stacks overlap");
    println!("Gap {gap}");
    assert!(gap >= 1024, "less than 1 KiB between stacks");
    assert_eq!(address("__sstack_bottom"), floor);
    let supervisor_top = address("__sstack_top");
    assert_eq!(supervisor_top.checked_sub(floor), Some(41_984));
    assert_eq!(
        address("__stack_top").checked_sub(supervisor_top),
        Some(37_120)
    );

    // Static allocations have a size before the symbol type. Match by
    // path suffix so changes to the enclosing Rust function are harmless.
    let size = |suffix: &str| {
        let row = symbol(suffix);
        let mut fields = row.split_ascii_whitespace();
        let bytes = fields.nth(1).expect("symbol size");
        assert_eq!(
            fields.next().map(str::len),
            Some(1),
            "missing size in {row}"
        );
        u32::from_str_radix(bytes, 16).expect("hexadecimal size")
    };
    assert_eq!(size("::usb_host::controller::INPUT"), 2048);
    assert_eq!(size("::usb_host::controller::CONTROL"), 4096);
    assert_eq!(size("::usb_host::controller::OUTPUT"), 96); // Includes padding.
    println!("Pump bytes {}", size("::usb_host::controller::irq::PUMP"));
    assert_eq!(size("::PAGES"), 8193);
}
