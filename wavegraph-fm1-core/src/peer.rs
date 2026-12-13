//! FM-1 CPU1 lifecycle. The BSP owns the ROM handoff, status line, exception
//! vector and hardware hold. CPU1 has one fixed entry and never enables IRQs.

use fm1::{cpu1, identity::core_id, stack};
use fm1_rticx::bsp;

unsafe extern "C" {
    fn fm1_cli();
    fn wavegraph_dsp_main() -> !;
}

/// Release CPU1 once. One means the BSP verified both the challenge response
/// and the CPU1 ROM execution context. Every failure returns with CPU1 held.
///
/// # Safety
/// CPU0 only, once in RTICX init before Board::take configures TIMER4 and
/// before enabling interrupts. The BSP reset entry must have held the peer
/// before the CRT touched static storage. Every CPU1 worker path must fit
/// within the 12 KiB user stack reserved by `wavegraph-runtime.x`.
pub unsafe fn start() -> u32 {
    // SAFETY: the caller provides the exclusive early boot context.
    (unsafe { cpu1::start() }) as u32
}

/// Permanently hold a failed peer before returning control to CPU0. Owned
/// Rust storage still belongs to its last owner after this call.
pub(super) fn stop() {
    assert_eq!(core_id(), Some(0), "only CPU0 may halt CPU1");
    // SAFETY: the native operation masks CPU0 interrupts for the hold and
    // restores the saved exception vector. It is idempotent after shutdown.
    unsafe { cpu1::stop() };
}

/// Observe faults after a successful boot. The BSP status belongs to CPU0.
pub(super) fn healthy() -> bool {
    core_id() == Some(0) && cpu1::healthy()
}

/// The ROM entry in SRAM invokes this symbol instead of the example DSP loop.
// SAFETY: only the checked BSP CPU1 entry calls this private C ABI.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".cpu1.text.wavegraph_ready")]
extern "C" fn fm1_cpu1_probe_word(challenge: u32) -> ! {
    // SAFETY: the BSP has installed and checked the final USP and SSP before
    // this callback. Publish readiness on that stack and enter the fixed worker.
    unsafe {
        cpu1::ready(challenge);
        wavegraph_dsp_main()
    }
}

/// Number of contiguous untouched bytes at the bottom of the running DSP
/// stack. Only the owning core can inspect it.
///
/// # Panics
/// Called outside CPU1.
#[must_use]
pub fn cpu1_stack_free() -> u32 {
    assert_eq!(core_id(), Some(1), "DSP stack belongs to CPU1");
    stack::watermarks().expect("CPU1 stack").user_free
}

/// Untouched bytes at the bottom of the CPU0 user and supervisor stacks, respectively.
///
/// # Panics
/// Called outside CPU0.
#[must_use]
pub fn cpu0_stack_free() -> (u32, u32) {
    assert_eq!(core_id(), Some(0), "CPU0 owns these stacks");
    let marks = stack::watermarks().expect("CPU0 stacks");
    (marks.user_free, marks.supervisor_free)
}

/// Return to m-bootloader without leaving a CPU fetching WaveGraph from flash.
pub fn download() -> ! {
    if core_id() != Some(0) {
        // SAFETY: CPU1 is the single writer of the diagnostic status. A
        // panicking DSP reports a fault then parks until CPU0 holds it.
        unsafe { cpu1::fault_and_park() }
    }
    // SAFETY: this CPU0 terminal path masks interrupts, holds the peer and
    // restores the shared exception vector before requesting a chip reset.
    unsafe {
        fm1_cli();
        cpu1::stop();
    }
    bsp::enter_download_mode()
}
