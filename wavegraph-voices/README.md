# wavegraph-voices

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Build an instrument out of reusable sound sources and voice allocation
logic. The voices are `no_std` and require no allocator. The host picks the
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

## Wire a subtractive voice

The monosynth and polysynth share [subtractive.wg][wiring]. Follow a
`CutoffHz(1200)` edit from the `cutoff` inlet to `voice.filter.cutoff`.
The generated handler calls `SubtractiveVoice::set_cutoff_hz` on that
voice at the event frame. A polyphonic bank sends the edit to every slot,
so the next note starts with the same cutoff as the held notes.

There are two entry points in the same file. The instruments enable the
`build` feature of `wavegraph-voices` only in `[build-dependencies]` to
compile the `Subtractive` control routes. Leave it off the embedded
target. The build script of `wavegraph-voices` compiles `SubtractiveSignal`
into the body of `SubtractiveVoice::render_if_active` for all callers.
Only the build host needs the compiler.

Between events, one sample loop runs six operations per active voice.
The oscillator feeds the four-pole filter, then the VCA. Both ADSRs
advance once per frame so switching the filter source picks up the
current level. The selector and VCA share the amp sample.

During idle suspension, the voice advances its free-running oscillator
phase, PWM clock, and cutoff slew once for the entire span.
The polyphonic bank still owns slot selection and mixing. For a custom
bank without its own build script, use `SubtractiveVoice::apply` and
`SubtractiveVoice::render_if_active` to run the same schedule.

[wiring]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-voices/subtractive.wg

## Choose the parts

- [`SineOperator`] reads a sine at a phase offset, then advances its
  underlying phase by the pitch increment. [`FeedbackSine`] also routes
  the previous Q15 sample back to the phase input. In the [FM graph][fm],
  the modulator uses feedback and the carrier needs only its phase.
- [`Pwm`] sweeps a pulse edge with a triangle at audio sample resolution.
  One clock can drive several waves. Advance it through rests so the
  next key joins the sweep already in progress.
- [`VoiceBank`] assigns a fixed set of voices and chooses which note to
  steal. [`Keyboard`] handles polyphonic, chord, and unison modes.
- [`percussion`] models strikes, oscillators, resonators, and noise.
  The 808 and 909 set their own tunings, decay times, and choke rules.
- Enable `pcm` for mono and stereo one-shot playback. The 909 uses the same
  cursor for its cymbals that the sampler uses for a one-shot. Enable
  `resample` for rate conversion or `packed-pcm` for FM-1 packed audio.
  Packed playback needs Rust 1.95. Other features support Rust 1.88.

[fm]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-fm/fm.wg

The PCM word types and conversions live in [`wavegraph_core::sample`].
Use [`render_mono_events`] to dispatch messages between render spans
when building a custom mono processor.

## Move a pulse edge

On a square wave, shape sets how far the falling edge can move toward
the start of the oscillator cycle. A shape of 80 moves it from 50% to
20% duty at the narrowest point. The pitch stays fixed as the changing
balance of harmonics makes a held chord shimmer.

```rust
use wavegraph_voices::{PwmRate, SubtractiveMessage as Message, SubtractiveVoice, Tuning, Waveform};

let tuning = Tuning::new(44_100, 1).expect("audio rate");
let mut voice = SubtractiveVoice::new(&tuning);
voice.apply(Message::Waveform(Waveform::Square));
voice.apply(Message::OscillatorShape(80));
voice.apply(Message::PwmRate(PwmRate::from_tenths_hz(10))); // One sweep per second.
```

Send [`PwmRate::OFF`] to hold that 20% width. The sweep pauses at its
current phase and resumes there when you set a nonzero rate. With the
clock running, even a switch to another waveform keeps time.

## Remember a chord

Hold C4, E4, and G4, then capture their MIDI pitches with [`Chord::learn`].
The lowest note becomes the reference key. Play D4 and the same intervals
give D4, F#4, and A4. Turn the inversion up once and the D moves above
the A. Releasing D recalls the previous held key and its strike velocity.

```rust
use wavegraph_core::midi::Note;
use wavegraph_voices::{Chord, Keyboard, VoiceMode};

let memory = Chord::learn([67, 60, 64]).expect("C major");
let mut keys = Keyboard::EMPTY;
keys.set_mode(VoiceMode::Chord(memory.invert(1)));
keys.press(Note { number: 62, velocity: 100 });
let pitches = [0, 1, 2, 3].map(|i| keys.voice(i).map(|note| note.number));
assert_eq!(pitches, [Some(66), Some(69), Some(74), None]);
```

Use [`Chord::turn`] to browse the 24 factory shapes or [`Chord::from_intervals`]
to place notes up to 24 semitones either side of the key. For a low octave
under a minor triad, try `[-12, 0, 3, 7]`. To stack four copies of one note,
choose [`VoiceMode::Spread`]. A width of 0 puts all four in tune, 50 matches
[`VoiceMode::Unison`], and 100 doubles the detuning.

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
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-voices/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-voices/LICENSE-MIT
[crate-badge]: https://img.shields.io/crates/v/wavegraph-voices?logo=rust
[crate]: https://crates.io/crates/wavegraph-voices
[docs-badge]: https://docs.rs/wavegraph-voices/badge.svg
[docs]: https://docs.rs/wavegraph-voices/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-voices.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-voices.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
