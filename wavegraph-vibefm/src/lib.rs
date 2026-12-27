//! A four-channel acid rack for VIBE FM.
#![no_std]
#![cfg_attr(
    not(target_arch = "wasm32"),
    allow(
        dead_code,
        reason = "Host tests exercise the VIBE callback components individually"
    )
)]

#[cfg(target_arch = "wasm32")]
mod abi;
mod controls;
mod edit;
mod guitar;
mod held;
mod hoover;
mod instrument;
mod link;
mod output;
mod panel;
mod performance;
mod poly;
mod rack;
mod save;
mod scope;
mod sequence;
mod splash;
mod supersaw;
mod synth;

#[cfg(all(target_arch = "wasm32", not(test)))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    core::arch::wasm32::unreachable()
}

// The Playground loads the Wasm on its own, without the bundle's license files.
#[cfg(target_arch = "wasm32")]
#[used]
#[unsafe(link_section = "wavegraph.notices")]
static NOTICES: [u8; include_bytes!("../NOTICES").len()] = *include_bytes!("../NOTICES");
