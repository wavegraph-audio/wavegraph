# wavegraph-polysynth

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Play chords with the same oscillator, four-pole filter, and VCA envelope as
[`wavegraph-monosynth`][monosynth]. `Polysynth<'_, N>` holds `N` independent
[subtractive voices][shared] and borrows one tuning table. Four voices give
an SH-01A-inspired setup. Each slot runs the monosynth's
[WGL patch][wiring] in one sample loop per active voice. The bank still
mixes in spans of up to 32 frames and chooses a slot before sending the
note to the patch. When it steals a held key, the old key reaches `off`
before the new one reaches `on` at the same frame.

[wiring]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-voices/subtractive.wg

Both instruments export `wavegraph_voices::SubtractiveMessage` as `Message`. Waveform,
cutoff and envelope edits reach every voice at the event's frame, including
voices in release and voices waiting for their first note. The mono outlet
sums the voices at their original level and clips the final mix to the
signed 24-bit PCM range. Rendering uses no heap allocation.

Set `FilterEnvelopeDepth` to open each filter with its own voice's amp ADSR.
For a separate cutoff contour, set `FilterEnvelope` and choose
`FilterEnvelopeSource::Filter`. All voices share the source, depth and ADSR
settings. Each voice tracks its own key's attack and release.

With `Waveform::Square`, send `Message::OscillatorShape(100)` and
`Message::PwmRate(PwmRate::from_tenths_hz(5))` for a two-second pulse
sweep from 50% duty down to 12.5% and back. Idle voices keep time, so
notes added to a chord join the current sweep. Send [`PwmRate::OFF`]
to hold the narrow pulse.

## Play a chord

Add the synth and the `wavegraph-core` types used to send events and render
the audio block.

```sh
cargo add wavegraph-polysynth@0.3.0-pre wavegraph-core@0.3.0-pre
```

```rust
use wavegraph_core::{Event, Process, ProcessContext};
use wavegraph_polysynth::{Message, Polysynth, Tuning, Waveform};

type Poly4<'a> = Polysynth<'a, 4>;

let tuning = Tuning::new(48_000, 1).expect("sample clock");
let mut synth = Poly4::new(&tuning);
let strike = |note| Event {
    frame: 16, port: 0, message: Message::NoteOn { note, velocity: 96 },
};
let events = [
    Event { frame: 0, port: 0, message: Message::Waveform(Waveform::Sawtooth) },
    strike(60), strike(64), strike(67),
];
let mut audio = [0.0_f32; 128];
synth.process(&mut ProcessContext {
    frames: audio.len(), inputs: &[], outputs: &mut [&mut audio],
    events: &events, emit: &mut Err,
});
assert_eq!(audio[..16], [0.0; 16]);
assert!(audio[16..].iter().any(|&sample| sample != 0.0));
```

A repeated pitch starts a new attack on its existing voice. A different
pitch takes an unused voice, then the voice whose key was released first.
When every key is held, the oldest strike gives up its voice. Note-off and
zero-velocity note-on release only the matching held key. Its tail rings
until the envelope finishes or the voice is reassigned.

`wavegraph-voices` supplies `VoiceBank<V, N>` for other instruments too. On a
strike, the instrument reports each slot as idle, held or released and
starts its own envelope on the selected slot. FM uses the carrier envelope
and Wavetable uses the amplitude envelope to decide when a slot is free.
Hoover reports the same states from its Alpha Juno envelope.

## Four-voice keyboard modes

`Keyboard` maps held MIDI keys to the four pitches an instrument should
render. In `Poly` each key gets a voice. In `Chord` or `Unison` the newest
held key supplies the root. Releasing it recalls the previous held key
with its original velocity. Use `Keyboard::step` to detune unison voices.

```rust
use wavegraph_core::midi::Note;
use wavegraph_polysynth::{Chord, Keyboard, VoiceMode};

let mut keys = Keyboard::EMPTY;
keys.mode = VoiceMode::Chord(Chord::MINOR_SEVENTH);
keys.press(Note { number: 60, velocity: 96 });
let pitches = [0, 1, 2, 3].map(|slot| keys.voice(slot).map(|n| n.number));
assert_eq!(pitches, [60, 63, 67, 70].map(Some));
```

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[monosynth]: https://docs.rs/wavegraph-monosynth/
[shared]: https://docs.rs/wavegraph-voices/latest/wavegraph_voices/struct.SubtractiveVoice.html
[crate-badge]: https://img.shields.io/crates/v/wavegraph-polysynth?logo=rust
[crate]: https://crates.io/crates/wavegraph-polysynth
[docs-badge]: https://docs.rs/wavegraph-polysynth/badge.svg
[docs]: https://docs.rs/wavegraph-polysynth/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-polysynth.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-polysynth.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-polysynth/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-polysynth/LICENSE-MIT
