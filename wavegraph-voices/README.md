# wavegraph-voices

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]

Build an instrument out of reusable sound sources and voice allocation
logic. This crate is `no_std` and requires no allocator. The host picks the
instrument and the instrument decides how to play and mix its voices.

## Play one voice

A [`SubtractiveVoice`] combines an oscillator, a four-pole filter, and
two envelopes. Share a tuning table between voices. Send messages
at the start of each span, or use the [`wavegraph_core::Process`] implementation
to handle a block of frame-timed events.

```rust
use wavegraph_voices::{SubtractiveMessage as Message, SubtractiveVoice, Tuning};
use wavegraph_core::sample::I24;

let tuning = Tuning::new(44_100, 1).expect("audio rate");
let mut voice = SubtractiveVoice::new(&tuning);
voice.apply(Message::NoteOn { note: 69, velocity: 100 });

let mut output = [I24::SILENCE; 128];
assert!(voice.render_if_active(&mut output));
assert!(output.iter().any(|&sample| sample != I24::SILENCE));
voice.apply(Message::NoteOff(69));
```

## Choose the parts

- [`VoiceBank`] assigns a fixed set of voices and chooses which note to
  steal. [`Keyboard`] handles polyphonic, chord, and unison modes.
- [`percussion`] models strikes, oscillators, resonators, and noise.
  The 808 and 909 set their own tunings, decay times, and choke rules.
- Enable `pcm` for mono and stereo one-shot playback. The 909 uses the same
  cursor for its cymbals that the sampler uses for a one-shot. Enable
  `resample` for rate conversion or `packed-pcm` for FM-1 packed audio.
  Packed playback needs Rust 1.95. Other features support Rust 1.88.

The PCM word types and conversions live in [`wavegraph_core::sample`].
Use [`render_mono_events`] to dispatch messages between render spans
when building a custom mono processor.

## License

The Rust code is licensed under either the [Apache License, Version 2.0][apache]
or the [MIT License][mit] at your option.

The oscillator adapted from the [FM-1 waveform example][voice] carries the
FM-1 Rust Developers' [MIT notice][mit]. Retain that notice with copies or
substantial portions of the oscillator under either option.

[voice]: https://github.com/fm1-rust/fm1-rust/blob/a4a770c8743cee972cfbfb5478145e5198be4550/fm1-rticx/examples/rticx-waveform/voice.rs
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-voices/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-voices/LICENSE-MIT
[crate-badge]: https://img.shields.io/crates/v/wavegraph-voices?logo=rust
[crate]: https://crates.io/crates/wavegraph-voices
[docs-badge]: https://docs.rs/wavegraph-voices/badge.svg
[docs]: https://docs.rs/wavegraph-voices/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-voices.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-voices.yml
