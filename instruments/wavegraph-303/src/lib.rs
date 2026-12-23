//! A monophonic, heap-free TB-303 bass voice for WaveGraph.
//!
//! Start with a single accented note. Halfway through this block, slide up a
//! fifth while the gate is still open. The oscillator moves toward G and the
//! envelopes continue from where they were on C.
//!
//! ```
//! use wavegraph_303::{Message, Tb303};
//!
//! let mut bass = Tb303::new(48_000.0);
//! let mut audio = [0.0; 128];
//!
//! bass.apply(Message::NoteOn { note: 36, accent: true, slide: false });
//! bass.render(&mut audio[..64]);
//!
//! bass.apply(Message::NoteOn { note: 43, accent: false, slide: true });
//! bass.render(&mut audio[64..]);
//! # assert!(audio.iter().any(|&sample| sample != 0.0));
//! ```
//!
//! ## Inside the voice
//!
//! [The WGL patches](https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-303/tb303.wg)
//! wire the contours, voice, and output taps at build time. On the slide
//! above, C13 can keep sweeping the cutoff as the VCA's accent boost
//! fades. Follow the same contours in isolation with
//! [`envelopes::Envelopes::advance`].
//!
//! [Oscillator and glide](VoiceParams#oscillator-and-glide) follows the pitch
//! voltage, ramp generator, and waveform switch into a digital oscillator.
//!
//! ### Diode ladder filter
//!
//! The [circuit walkthrough](VoiceParams#diode-ladder-filter) traces Q12 and
//! four capacitors to the pole frequencies, feedback equation, and saturation
//! curves. [Why repeated accents squelch harder](envelopes#why-repeated-accents-squelch-harder)
//! follows the separate control path that sweeps the filter on successive notes.
//!
//! ### Amplifier and output
//!
//! [Filter output and VCA](VoiceParams#from-the-filter-to-the-vca) follows
//! the audio into the amplifier, [`Muffler`], and [overdrive](Tb303::overdrive).
//! A host can add a separate stereo send with [`reverb::Reverb`].
//!
//! ## Reading the Saw and Square scopes
//!
//! The [illustrated tour] renders the same performance twice with [`Tb303`].
//! Only the waveform switch changes between the two takes. Each playable
//! scope follows its own recording. The comparison scopes linked below use
//! native floating-point values so you can also see how much level changes
//! between stages. The circuit diagrams identify the corresponding hardware.
//!
//! | Scope | Where to sample in the renderer |
//! | --- | --- |
//! | [Waveform switch] | The return value of `Voice::osc`, before the ladder input gain. Saw and the 50% pulse have their native relative levels. |
//! | [Filter output] | `y` after the two filter ticks, resonance-dependent bass makeup, and output high-pass, immediately before the VCA. |
//! | [Accent sweep] | `3 * accent * capacitor`, in **octaves added to cutoff**. This control trace is identical in both takes. The audio underneath shows what the moving cutoff does to each waveform. |
//! | [VCA] | The same filter sample before and after `Contours::amplify(y) * 0.265`. Closing the gate releases the amplitude envelope while the oscillator continues to run. |
//! | [Clean and driven] | With [`Muffler::Off`], the clean tap carries the VCA output. The driven branch passes it through [overdrive](Tb303::overdrive). The comparison scope uses unity outlet gain for both. |
//!
//! At 48 kHz and 125 BPM a sixteenth is 5,760 frames (120 ms). Each take
//! starts with three accented MIDI note 36 gates, each 3,456 frames (72 ms)
//! long. The short scope windows start 15 ms into the third gate and end
//! 30 ms later. Compare panels on the same axes. The accent and VCA scopes
//! also show longer windows so you can see what carries into the next gate.
//!
//! The selected take starts with 160 Hz on the cutoff control, 0.75 octaves
//! of envelope modulation, 0.30 s decay, full resonance and accent, and
//! 72% overdrive. At those settings the three accent contributions peak at
//! 1.84, 2.21, and 2.32 octaves. The base cutoff moves only in the second
//! bar. All individual auditions and the finished line use a common gain
//! of 0.30 before PCM conversion. The 480 ms stage auditions and the 240 ms
//! G2-to-C3 oscillator slides have 4 ms fades at their cut boundaries to
//! avoid clicks. The slide changes the target pitch halfway through its clip
//! while the oscillator keeps its phase. The continuous two-bar takes
//! retain the original note attacks and release tails. The separate
//! recording of Square at quarter and full resonance bypasses the overdrive
//! and uses unity gain for both halves. The isolated ladder experiment uses
//! another stimulus. It feeds a 64 ms burst of C2 saw followed by digital
//! silence, into a ladder with a fixed 600 Hz cutoff target. Both resonance settings
//! receive the same 2x listening gain. The tap is before the VCA, so the
//! decay after the input stops measures filter ringing.
//!
//! The [tour example] contains the score, control changes, and initial
//! conditions. To render one of the recordings, run either command below.
//! Both write mono, little-endian, signed 16-bit PCM at 48 kHz.
//!
//! ```sh
//! cargo run -q -p wavegraph-303 --example saw_and_square > saw-and-square.s16le
//! cargo run -q -p wavegraph-303 --example saw_and_square -- --resonance > resonance-pair.s16le
//! ```
//!
//! [illustrated tour]: https://wavegraph.org/303/
//! [Waveform switch]: https://wavegraph.org/303/images/tour-oscillator.svg
//! [Filter output]: https://wavegraph.org/303/images/tour-resonance.svg
//! [Accent sweep]: https://wavegraph.org/303/images/tour-accent.svg
//! [VCA]: https://wavegraph.org/303/images/tour-vca.svg
//! [Clean and driven]: https://wavegraph.org/303/images/tour-overdrive.svg
//! [tour example]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-303/examples/saw_and_square.rs
//!
//! ## Playing and editing
//!
//! [`Tb303`] accepts [`Message`]s at sample offsets inside a block and can
//! render floating-point or signed 24-bit audio. [`Program`] holds the ten
//! editable controls in their native units. [`Performance`] resolves a manual
//! edit or a sequencer clip against those settings. See [`presets`] for factory
//! sounds and [`tb03`] for routing CCs to a Roland TB-03.

#![no_std]
#![deny(unsafe_code)]
#![cfg_attr(
    feature = "ui",
    doc = "The [`ui`] module maps rack, touch, and encoder controls to the same messages."
)]
#![cfg_attr(
    feature = "rack-presets",
    doc = "See [`presets::rack`] for the FM-1 factory channel effects."
)]

#[cfg(feature = "catalog")]
mod catalog;
mod dsp;
pub mod envelopes;
mod instrument;
mod muffler;
mod overdrive;
mod parameter;
pub use parameter::DESCRIPTORS;
pub mod presets;
mod program;
pub mod reverb;
pub mod tb03;
#[cfg(feature = "catalog")]
pub use catalog::INSTRUMENT;

#[cfg(feature = "ui")]
pub mod ui;
mod voice;

pub use instrument::{Destination, Message, Tb303, Waveform};
pub use muffler::Muffler;
pub use presets::FactoryPreset;
pub use program::{Parameter, Performance, Program};
pub use voice::VoiceParams;
