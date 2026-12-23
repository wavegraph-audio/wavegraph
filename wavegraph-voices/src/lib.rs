#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

#[cfg(feature = "build")]
extern crate std;

mod bank;
#[cfg(feature = "build")]
pub mod build;
mod filter;
pub mod keyboard;
mod pwm;
mod sine;
mod subtractive;

#[cfg(feature = "pcm")]
pub mod pcm;
pub mod percussion;

pub use bank::{VoiceBank, VoiceState};
pub use filter::FourPoleLowPass;
pub use keyboard::{Chord, Keyboard, VoiceMode};
pub use pwm::{Pwm, PwmRate};
pub use sine::{FeedbackSine, SineOperator, sine_q15};
pub use subtractive::{FilterEnvelopeSource, SubtractiveMessage, SubtractiveVoice, Waveform};
pub use wavegraph_core::Tuning;
pub use wavegraph_envelopes::adsr::Adsr;

use wavegraph_core::ProcessContext;

/// Render a mono instrument between sample-accurate control events.
///
/// Events at the same frame run in input order. The renderer receives
/// empty spans too, including before a frame-zero event.
///
/// # Panics
/// Panics if the first output is missing, the events are out of order,
/// or an event falls beyond the end of the output.
#[inline]
pub fn render_mono_events<I, M: Copy, S>(
    instrument: &mut I,
    cx: &mut ProcessContext<'_, '_, M, S>,
    apply: impl Fn(&mut I, M),
    render: impl Fn(&mut I, &mut [S]),
) {
    let output = &mut cx.outputs[0];
    let mut start = 0;
    for event in cx.events {
        render(instrument, &mut output[start..event.frame]);
        apply(instrument, event.message);
        start = event.frame;
    }
    render(instrument, &mut output[start..]);
}
