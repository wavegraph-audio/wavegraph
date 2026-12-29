//! Only metadata enters the read decision. Model arbitrary cache tags and
//! pending requests, omitting payloads, wakeups, and transport resources.
//! The FAT geometry checks assume a power-of-two cluster size from a
//! parsed boot sector, or zero for an unknown layout.
#![cfg(all(feature = "usb-queue", any(kani, test)))]

use core::{cell::Cell, ops::Range};

struct Sector {
    block: u32,
}

struct Medium {
    cluster: u8,
    data_start: u32,
    volume_end: u32,
    changed: bool,
    confirmed: bool,
    sectors: [Sector; 1],
}

struct Exchange {
    action: Cell<&'static str>,
    pcm: Cell<Option<stream::PcmDemand>>,
}

#[derive(Clone)]
struct ReadBuffer {
    victim: usize,
    promote: Option<u32>,
    singles: [Option<u32>; 2],
    runs: [Range<u32>; 2],
}

struct Server {
    pending: Option<u32>,
    blocks: Option<u32>,
    in_flight: Option<()>,
    medium: Medium,
    failed_bursts: u8,
}

struct Ahead {
    block: u32,
    victim: usize,
    next: Option<u32>,
}

include!(concat!(env!("OUT_DIR"), "/planner.rs"));

#[cfg(kani)]
mod proofs;

#[test]
fn one_byte_past_the_first_run_requires_a_second_read() {
    let server = Server {
        pending: Some(64),
        blocks: Some(80),
        in_flight: None,
        medium: Medium {
            cluster: 16,
            data_start: 64,
            volume_end: 80,
            confirmed: true,
            changed: false,
            sectors: [Sector { block: 0 }],
        },
        failed_bursts: 0,
    };
    let mut buffer = ReadBuffer {
        victim: 0,
        promote: None,
        singles: [None; 2],
        runs: [56..64, 0..0],
    };
    let exchange = Exchange {
        action: Cell::new("AUDIO"),
        pcm: Cell::new(None),
    };
    for (bytes, next) in [(0, None), (4096, None), (4097, Some(72))] {
        exchange.pcm.set(stream::PcmDemand::new(0, bytes, true));
        let plan = server.ahead(&exchange, &buffer).expect("aligned miss");
        assert_eq!((plan.block, plan.victim, plan.next), (64, 0, next));
        assert_eq!(server.burst_page(&mut buffer, 64, &exchange), Some(0));
        assert_eq!(
            server.burst_page(&mut buffer, 65, &exchange),
            (bytes > 0).then_some(1)
        );
    }
}
