# wavegraph-monosynth

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A monophonic synthesizer for WaveGraph. It has one message inlet for notes,
velocity, waveform, filter cutoff and envelopes, and one mono signal outlet. Sine, triangle,
sawtooth and square share a continuous 32-bit phase accumulator. Events take
effect at their frame offset. The oscillator keeps advancing through note-off.

The mono and polyphonic instruments use the same [subtractive voice][shared]
and [WGL patch][wiring]. A note reaches the `on` inlet at its frame offset.
The generated handler calls `strike` on the single voice. Until the next
event, a single sample loop runs the oscillator, both envelopes, the
envelope selector, the four-pole filter, and the amplifier in graph order.
To put it in a custom voice bank, use `wavegraph_voices::SubtractiveVoice`
directly. The original `Message` name still works in this crate.

For pitched percussion, `percussion::SweptTone` combines a phase-reset
rounded triangle with independent pitch and amplitude decay. A `Strike`
sets the initial bend and the length of the full-level attack. It runs as a
one-inlet, one-outlet process or renders a sample at a time. The 909 uses it
for the kick body and adds a short noise transient. Its snare uses two
instances of the same `RoundedTriangle` oscillator.

The [percussion module][percussion] follows a pulse through the 808 kick and
snare resonators. Its six-sample example shows why a second strike can
reinforce or cancel a ringing tone. The same module derives the band-pass
filter used by the 808 clap and cowbell, and explains the bipolar noise
source shared by the 808 and 909 voice implementations.

`Message::OscillatorShape(0)` selects each waveform's original shape.
Increasing it toward 100 narrows the square's duty cycle from 50% to 12.5%,
shortens the rising portion of the sine and triangle, or bends the second
half of the saw into a shark-tooth shoulder. Shape changes preserve pitch
and oscillator phase.

For pulse-width modulation, select `Waveform::Square`, set
`Message::OscillatorShape(80)`, and send
`Message::PwmRate(PwmRate::from_tenths_hz(10))`. The pulse sweeps from
50% duty to 20% and back once a second. [`PwmRate::OFF`] restores the
static width. The sweep leaves the filter and both envelopes independent.

Send `Message::CutoffHz(1_000)` to set the cutoff to 1 kHz. A sine wave at
that frequency drops by about 3 dB. The [SH-101]-inspired filter uses four
cascaded poles with resonance fixed at zero. It starts fully open and smooths
cutoff changes. The VCA scales the filtered signal by strike velocity and
envelope gain.

To open the filter with the amp ADSR, set a low base cutoff and send
`Message::FilterEnvelopeDepth(75)`. The cutoff follows the voice's amp
envelope independently of strike velocity. Depth ranges from 0 (the base
cutoff) to 100 (fully open at the peak of the envelope). Intermediate levels
interpolate the filter's pole coefficient.

For a separate cutoff contour, send `Message::FilterEnvelope(adsr)` and
`Message::FilterEnvelopeSource(FilterEnvelopeSource::Filter)`. Both ADSRs
track the key through legato and release, so switching between sources during
a note preserves each contour's progress. The initial source is
`FilterEnvelopeSource::Amp` with zero depth.

Use a VCA envelope message for a quick attack and a short tail.

```rust
use wavegraph_monosynth::{Adsr, Message};

let envelope = Message::VcaEnvelope(Adsr {
    attack_us: 8_000,
    decay_us: 160_000,
    sustain_percent: 70,
    release_us: 125_000,
});
```

The monosynth uses [wavegraph-envelopes](https://docs.rs/wavegraph-envelopes/) for its VCA.
Attack rises linearly to peak gain. Decay and release follow quadratic
curves to sustain and silence. Overlapping notes share a gate. Releasing the
current note starts the tail at its present level, and a fresh attack can
start from that tail. Adjusting a time mid-stage rescales the remaining
duration. Adjusting a held sustain level slews it over 4 ms. The default
`Adsr::GATE` gives immediate attack and release at full sustain.

The oscillator and its output level come from the [FM-1 waveform example][voice].
Full velocity peaks at about −24 dBFS. Sawtooth and square have sharp edges
and can alias at high pitches. Supply a `Tuning` for the output sample rate.
The same oscillator can render to `f32` or directly to signed 24-bit PCM.
The [engine example][engine] plays the shared voice from a compiled patch.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

The oscillator adapted from the [FM-1 waveform example][voice] carries the
FM-1 Rust Developers' [MIT notice][mit]. Retain that notice with copies or
substantial portions of the oscillator under either option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[voice]: https://github.com/fm1-rust/fm1-rust/blob/a4a770c8743cee972cfbfb5478145e5198be4550/fm1-rticx/examples/rticx-waveform/voice.rs
[engine]: https://github.com/wavegraph-audio/wavegraph/tree/main/wavegraph-dsp#follow-a-note-through-two-buses
[percussion]: https://docs.rs/wavegraph-voices/latest/wavegraph_voices/percussion/
[shared]: https://docs.rs/wavegraph-voices/latest/wavegraph_voices/struct.SubtractiveVoice.html
[wiring]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-voices/subtractive.wg
[SH-101]: https://support.roland.com/hc/en-us/articles/201921519-SH-101-Technical-Specifications
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-monosynth/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-monosynth/LICENSE-MIT

[crate-badge]: https://img.shields.io/crates/v/wavegraph-monosynth?logo=rust
[crate]: https://crates.io/crates/wavegraph-monosynth
[docs-badge]: https://docs.rs/wavegraph-monosynth/badge.svg
[docs]: https://docs.rs/wavegraph-monosynth/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-monosynth.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-monosynth.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
