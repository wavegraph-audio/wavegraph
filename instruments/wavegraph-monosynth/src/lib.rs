#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

use wavegraph_core::{Port, Process, ProcessContext, sample::FromSample};
use wavegraph_voices::SubtractiveVoice;
pub use wavegraph_voices::{
    Adsr, FilterEnvelopeSource, FourPoleLowPass, PwmRate, SubtractiveMessage as Message, Tuning,
    Waveform, percussion, sine_q15,
};

pub mod controls;

mod patch {
    include!(concat!(env!("OUT_DIR"), "/subtractive.rs"));
}

/// One subtractive voice with a message inlet and a mono signal outlet.
/// Starts silent with a sine wave, a fully open filter, and [`Adsr::GATE`].
/// Cloning copies the oscillator phase, filter state, and both envelopes.
#[derive(Clone, Debug)]
pub struct Monosynth<'a>(SubtractiveVoice<'a>);

#[cfg(feature = "ui")]
impl wavegraph_ui::Colorable for Monosynth<'_> {
    const COLOR_SCHEME: wavegraph_ui::ColorScheme = wavegraph_ui::ColorScheme::SUBTRACTIVE;
}

impl<'a> Monosynth<'a> {
    /// Create a voice using a precomputed tuning table.
    #[must_use]
    pub const fn new(tuning: &'a Tuning) -> Self {
        Self(SubtractiveVoice::new(tuning))
    }

    /// Suspend rendering after release while retaining oscillator phase.
    #[must_use]
    pub const fn with_idle_suspension(self) -> Self {
        Self(self.0.with_idle_suspension())
    }

    /// Render an event-free span. A suspended voice advances its phase and
    /// cutoff slew, leaves the buffer untouched, and returns `false`.
    #[must_use]
    pub fn render_if_active<S: FromSample<i32>>(&mut self, output: &mut [S]) -> bool {
        self.0.render_if_active(output)
    }
}

impl<S: FromSample<i32>> Process<Message, S> for Monosynth<'_> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, S>) {
        wavegraph_voices::render_mono_events(
            &mut self.0,
            cx,
            patch::apply,
            SubtractiveVoice::render,
        );
    }
}
