#![no_std]
//! Build a Rust audio application for the M-VAVE FM-1.
//!
//! Start with one sound. Write a [`Render`] implementation that fills 128
//! frames at a time. CPU1 runs it while CPU0 services the panel, display,
//! and audio output. A single [`AudioBlock`] carries controls to CPU1 and
//! comes back with the samples. Neither core needs a heap.
//!
//! # Build your first app
//!
//! 1. [Play a note](guide::tone). Run the example on your computer, then
//!    build the firmware and hear the same oscillator in the emulator or on the FM-1.
//! 2. [Make it your own](guide::project). Start a separate Cargo project
//!    and follow the first note from RTICX startup to the stereo output.
//! 3. [Add a control](guide::controls). Carry a fader setting to the renderer,
//!    bring a meter reading back, and decide when to display it.
//!
//! # Choose a starting point
//!
//! | What are you building? | Start here |
//! | --- | --- |
//! | A sound you can test on your computer | [`Render`] and [`AudioBlock`] |
//! | A fixed graph with one audio task | [`dsp_worker!`], [`Runtime::boot`], and [`Startup::start_blocking`] |
//! | A graph that needs radio calibration before CPU1 starts | [`Runtime::boot_with_timers`] |
//! | A rack with live edits or asynchronous startup | [`Startup::prime`], [`control`], and [`Driver::wait_first`] |
//! | A meter, recorder, or scope | [`Refilled`], [`Job`], and [`Driver::refill_with_tap`] |
//! | Diagnostics or a pause for flash storage | [`OutputHealth`], [`Fault`], [`peer`], and [`Driver::park`] |
//!
//! **Platform boundary.** The two traits, sample types, and edit queue work
//! on the host. The worker, board, and DAC APIs shown here are available
//! to firmware builds (`target_os = "none"`). RTICX schedules CPU0's tasks.
//! This crate connects them to the renderer. Your app chooses its instruments,
//! input mappings, and user interface.

#[cfg(feature = "fft")]
pub mod fft;
pub mod guide;
pub mod lamps;

pub use fm1_audio::{OUTPUT_FRAMES, OutputBlock, OutputHealth};
pub use wavegraph_dsp::control;

/// One reusable block that travels from CPU0 to CPU1 and back.
///
/// Choose `[i32; OUTPUT_FRAMES]` for mono or [`OutputBlock`] for stereo.
/// Both store signed Q23 samples. A value of `1 << 22` represents half
/// scale because the unit is `2^-23`. Use `i32` headroom while mixing.
/// The output stage applies MASTER and clips to the signed 24-bit range.
///
/// For a [knob or meter](guide::controls), put the extra fields beside
/// the samples in your own type. CPU0 prepares the controls, CPU1 fills
/// the samples, and CPU0 calls [`Self::write`] only for a current job.
///
/// ```
/// use wavegraph_fm1_core::{AudioBlock, OUTPUT_FRAMES};
///
/// let mut mono = [0_i32; OUTPUT_FRAMES];
/// mono[0] = 1 << 22;
/// let mut stereo = [[0; 2]; OUTPUT_FRAMES];
/// mono.write(&mut stereo);
/// assert_eq!(stereo[0], [1 << 22, 1 << 22]);
/// assert_eq!(stereo[1], [0, 0]);
/// ```
pub trait AudioBlock: Send + 'static {
    /// Copy the result to the cleared `[left, right]` frames before MASTER.
    /// This runs in CPU0's audio interrupt. Keep synthesis on CPU1.
    fn write(&self, out: &mut OutputBlock);
}

impl AudioBlock for OutputBlock {
    fn write(&self, out: &mut OutputBlock) {
        out.copy_from_slice(self);
    }
}

impl AudioBlock for [i32; OUTPUT_FRAMES] {
    fn write(&self, out: &mut OutputBlock) {
        for (frame, &sample) in out.iter_mut().zip(self) {
            *frame = [sample; 2];
        }
    }
}

/// The sound generator that CPU0 constructs once and transfers to CPU1.
///
/// Keep oscillator phase, envelopes, and filter history in `self` across
/// calls. Put inputs that vary each block in [`Self::Block`]. A renderer
/// can own a [bound patch](wavegraph_dsp::bytecode::Patch) or produce
/// samples directly. The [tone example](guide::tone) uses a patch.
///
/// One block lasts `128 * 544 / 24_000_000` seconds, about 2.90 ms at the
/// FM-1's nominal clock. Leave time for the handoff and output interrupt.
/// Avoid waiting on panel input, storage, or a task on the other core.
pub trait Render: Send + 'static {
    /// Shared input snapshot, output samples, and optional application telemetry.
    type Block: AudioBlock;

    /// Fill every sample in a reused block. Old samples may still be present.
    ///
    /// `first_frame` counts stereo frames from zero. For a scheduled event
    /// at frame 150 in the block starting at 128, use offset `150 - 128 = 22`.
    /// After a gap, advance a sequencer by the missing frames before
    /// rendering. Subtract the previous block's end frame from this start.
    fn render(&mut self, first_frame: u64, block: &mut Self::Block);
}

#[cfg(any(target_os = "none", doc, test))]
mod handoff;
#[cfg(any(target_os = "none", doc, test))]
pub use handoff::Job;

#[cfg(any(target_os = "none", doc, test))]
pub mod peer;
#[cfg(any(target_os = "none", doc, test))]
mod runtime;
#[cfg(any(target_os = "none", doc, test))]
pub use fm1::cpu1::BootStatus;
#[cfg(any(target_os = "none", doc, test))]
pub use runtime::{Driver, Fault, Refilled, Runtime, StartError, Startup};

/// Start the digital-to-analog converter (DAC) muted and consume the
/// half pending after codec startup. This keeps that initial release
/// separate from the worker's first rendered block.
///
/// [`Startup::start_blocking`] does this for you. For asynchronous startup
/// call it on CPU0 after [`Driver::wait_first`]. Keep ALNK0 masked until
/// the interrupt task can access both the output and its [`Driver`].
///
/// # Errors
/// Propagates the audio port's clock and busy errors.
#[cfg(any(target_os = "none", doc, test))]
#[inline]
pub fn start_output(
    port: fm1_audio::AudioPort,
) -> Result<fm1_audio::Output, fm1_audio::StartError> {
    let mut output = fm1_audio::Output::start(port)?;
    output.render_with_interval(fm1_audio::MasterLevel::MIN, |_, _| {});
    Ok(output)
}
