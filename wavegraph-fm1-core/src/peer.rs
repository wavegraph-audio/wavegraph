//! Start the DSP core, measure stack usage, and handle terminal failures.
//!
//! The board support package (BSP) brings CPU1 out of reset and checks
//! that it is executing on the stacks reserved by the linker. CPU1 then
//! waits for the renderer supplied by CPU0. Its fixed entry point comes
//! from [`dsp_worker!`](crate::dsp_worker). It runs with interrupts masked.
//!
//! For stack diagnostics, sample [`cpu1_stack_free`] in the renderer and
//! pass the result back in your audio block. Call [`cpu0_stack_free`] from
//! a lower-priority CPU0 task. Both scans count bytes that still contain
//! the startup pattern. Untouched gaps can overstate the margin, and the
//! scan costs more time when more bytes are free. Sample sparingly.

use fm1::{cpu1, identity::core_id, stack};

unsafe extern "C" {
    fn fm1_cli();
    #[cfg(target_os = "none")]
    fn wavegraph_dsp_main() -> !;
}

/// Release CPU1 and wait for its startup handshake.
///
/// Most applications should use [`Runtime::boot`](crate::Runtime::boot)
/// to acquire the board in the correct order. Use this lower-level call
/// when you need to handle a boot failure before taking the board.
///
/// A return value of `1` means the BSP verified both the challenge response
/// and the CPU1 execution context. CPU0 can now connect the renderer.
/// The first block still needs to be requested and rendered before starting
/// the DAC. Any other return value leaves CPU1 held until reset.
///
/// # Safety
/// Call once on CPU0 in RTICX `init`, with interrupts masked. The BSP
/// uses TIMER4 to time the handshake, so call before `Board::take`
/// configures that timer for the application. The reset entry must have
/// held CPU1 while the startup code initialized static storage. The worker
/// may already have replied when CPU0 rejects the launch. It must tolerate
/// being stopped at any instruction without leaving a lock held or a
/// cleanup action pending for CPU0.
///
/// Every worker path must fit the 12 KiB user stack reserved by
/// `wavegraph-runtime.x`. Keep worker storage reserved until reset, even
/// after a fault. Use the runtime's handoff for shared blocks and observe
/// the BSP's flash and cache restrictions.
#[must_use]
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
#[cfg(target_os = "none")]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".cpu1.text.wavegraph_ready")]
extern "C" fn fm1_cpu1_probe_word(challenge: u32) -> ! {
    // SAFETY: the BSP has installed and checked the final USP and SSP.
    // The reply may race a timeout. The fixed worker waits for a separate
    // publication from CPU0 before touching the renderer or its mailboxes.
    unsafe {
        cpu1::ready(challenge);
        wavegraph_dsp_main()
    }
}

/// Estimate the remaining CPU1 user stack margin in bytes.
///
/// Exercise the most demanding patch before sampling. A small margin is
/// a reason to move large temporary buffers into static storage.
///
/// # Panics
/// Called outside CPU1.
#[must_use]
pub fn cpu1_stack_free() -> u32 {
    assert_eq!(core_id(), Some(1), "DSP stack belongs to CPU1");
    stack::watermarks().expect("CPU1 stack").user_free
}

/// Estimate CPU0 stack margins in bytes, as `(user, supervisor)`.
///
/// Check the user stack after initialization and the supervisor stack
/// after running the audio interrupt alongside panel and display work.
///
/// # Panics
/// Called outside CPU0.
#[must_use]
pub fn cpu0_stack_free() -> (u32, u32) {
    assert_eq!(core_id(), Some(0), "CPU0 owns these stacks");
    let marks = stack::watermarks().expect("CPU0 stacks");
    (marks.user_free, marks.supervisor_free)
}

/// Terminal exit used by the firmware's panic handler.
///
/// CPU0 stops CPU1 before returning to the bootloader so that neither
/// core fetches application code while flash is being replaced. On CPU1
/// this function instead reports a worker fault and parks until CPU0
/// holds the core. CPU0 decides how to handle that fault.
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
    fm1::enter_download_mode()
}
