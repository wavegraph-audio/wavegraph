# wavegraph-guitar

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A four-voice, `no_std` plucked guitar for WaveGraph. **001 9PM** starts
with a metallic pluck that swells as it rings. Hold a key for a steady
note and use slides or the pitch wheel to bend it. The sound is an
original synthesis inspired by late-1990s dance leads. It uses no recordings.
**002 NYLON** gives chords a softer attack. **003 HOOKY** models a fretless
bass with a round fundamental and a swell of upper harmonics after the pluck.

## Listen

From the workspace root, print four bars at 126 BPM.

```sh
cargo run --release -p wavegraph-guitar --example nine_pm -- target/guitar
```

Compare `WaveGraph-Guitar-Dry.wav` with `WaveGraph-Guitar-Straight.wav` for
the bend alone. `WaveGraph-Guitar-9PM.wav` adds the stereo room and echoes.
`WaveGraph-Guitar-Nylon.wav` plays the same gestures through the nylon tone.
The example programs bends on individual picks. All four prints
use the same streaming processor in 128-frame blocks at 48 kHz.

## Follow a note

1. [`Guitar::apply`] assigns a key with [`wavegraph_voices::VoiceBank`].
   A new strike on the same key replaces its vibration. Other notes overlap.
2. [`Tone`] selects one of seven harmonic recipes. Thirteen cosines
   form four initial waveforms. Each seeds a
   [`wavegraph_delay::FixedKarplusStrong`] loop exactly once.
3. [`Message::Slide`], [`Bend`], and [`Message::PitchBend`] change how fast
   each [`wavegraph_delay::ResampledString`] advances. The four strings
   keep their phases and decaying overtones through the gesture.
4. [`Guitar`] brings the body in behind the pick. [`Guitar::render`] mixes
   the dry voices to mono. Note-off damps a string over 42 ms. Leave
   headroom for chords and send the result to shared effects.

```rust
use wavegraph_guitar::{Guitar, Message, Params};

let mut guitar = Guitar::new(48_000).expect("supported rate");
guitar.apply(Message::Program(Params::NINE_PM));
guitar.apply(Message::NoteOn { note: 69, velocity: 100 });
let mut block = [0_f32; 128];
guitar.render(&mut block);
guitar.apply(Message::Control(1, 64));
guitar.render(&mut block);
assert!(block.iter().any(|x| x.abs() > 0.001));
```

## Trace the voice in WGL

Follow a pick through [`guitar.wg`][wiring]. Once per sounding key and
sample, `frame` supplies the pitch and four gains. The pitch cable carries
one [`wavegraph_delay::StringPitch`] to all four strings. The root
carries the fundamental, the body carries harmonics 2 to 4, the edge
5 to 7, and the air 8 to 13.

Trace `connect air.out treble.audio`. The treble gain fades out as the
highest partial approaches Nyquist. The string keeps vibrating, so a
slide down brings back the decayed sound of the original pick. The four
weighted signals add in order before the final velocity gain.

The build binds each `String` instance to its own delay line and compiles
the connections into the sample loop. Full and compact voices share that
wiring. The intermediate signals are local values.

[wiring]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-guitar/guitar.wg

## Play and edit

[`CompactGuitar`] plays four notes in less than 4 KiB of writable memory.
The build samples the same pick cycles into 28, 47, 56, and 56 slots per note,
about a quarter of the usual delay storage. A lighter two-tap filter
approximates the original decay at low harmonics. Shorter loops change
the brightest partials slightly. The `compact` Cargo feature reduces the
size of the read-only pick tables without changing the string lengths.

Every string advances at audio rate. Short strings and, in `compact`
builds, full-length strings interpolate pitch and band gains between
control points on steady notes. At 44.1 kHz
these are 16 frames apart during the attack and 64 frames apart after
20 ms. New picks, wheel moves, slides, and releases take effect at the
event frame, even inside a span. Slides and programmed bends compute
pitch every frame. Rendering the same events in smaller blocks preserves
the voice's interpolation clock.

Use [`GuitarVoices::set_output_gain`] to leave headroom for chords before
integer conversion. A gain of 0.5 compensates for the approximate doubling
of RMS level when four equally loud, uncorrelated notes sound together.
Coincident peaks can still be louder.

For a fretless slide, load HOOKY with [`Params::BASS`], pick A1 (MIDI 33), and send
[`Message::Slide`] to E2 (40). Slide back to 33 before releasing it.
For independent strings, send successive [`Message::NoteOn`] events.
Hold F3 (53) as you pick C4 (60), then pick F3 again. Only F3 restarts.
Each string rings until damped by its own release or stolen by a new pick.
The instrument follows the incoming MIDI pitches in every register.

All three [`PRESETS`] start with bend depth at zero.
CC1 runs from center to +2 semitones. The typed pitch wheel spans
-2 to +2. Both write the same live offset, added to the automatic bend on
every ringing note. WaveGraph's shared MIDI input currently routes CC1.
A caller with signed 14-bit wheel data can send [`Message::PitchBend`]
directly. CC123 releases the keys, and CC120 silences them immediately.

[`DESCRIPTORS`] gives the native controls. Edits take effect on the next pick.

| Control | CC | Range | 9PM |
| --- | --- | --- | --- |
| Depth | 16 | -12 to +12 semitones | 0 |
| Delay | 17 | 0 to 1000 ms | 262 |
| Rise | 18 | 1 to 1000 ms | 110 |
| Hold | 19 | 0 to 1000 ms | 131 |
| Return | 20 | 1 to 1000 ms | 100 |
| Tone | 74 | Glass (0-42), Nylon (43-84), or Bass (85-127) | Glass |

Enable `catalog` and add `&wavegraph_guitar::INSTRUMENT` to a host's
instrument list to use the WGL kind `guitar`. Bind MIDI to `guitar.1` and
connect `guitar.1.out` to a strip. The optional rack adapter allocates
during setup. The core voice owns its history and renders without a heap.

## Embedded leads

[`Guitar`] is the four-voice default. Use [`GuitarVoices<1>`] for a lead
with one independent string bank. Send [`Message::NoteOn`] for a fresh
pick. [`Message::Slide`] moves the newest held voice to another pitch
and transfers the gate to the new key. A slide into silence picks the
note at the supplied velocity.

The first slide to a different key takes over the automatic bend for
the rest of the pick. If a programmed bend has taken A4 up to B4, sliding to
B4 holds that pitch. Slide back to A4 to bring it home. The live wheel
still works throughout, and the next pick starts a fresh bend.

The host tracks the keys that are still down. To play a trill, pick C,
slide to G when the player presses G, and slide back to C when they lift
G. Release C to damp the string. The pitch covers about 95% of the
interval in 60 ms. A change of direction starts at the current pitch,
even while the first slide is still moving.

With `compact`, the long strings reconstruct a cycle from three starting
values per harmonic. The seven recipes use 7 x 13 x 3 x 4 = 1,092 bytes of
oscillator data. The short strings read the finished cycles directly,
so a chord never reconstructs four full plucks on the audio thread.
Their signed 16-bit samples take 7 x 187 x 2 = 2,618 bytes before
alignment and filter weights. Both formats limit the initial sample
error to 2^-18 of full scale relative to their uncompressed cycles.
Tuning uses single-precision exponentials. Use [`Bend::curve`] to draw
the same automatic gesture the voice follows.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-guitar?logo=rust
[crate]: https://crates.io/crates/wavegraph-guitar
[docs-badge]: https://docs.rs/wavegraph-guitar/badge.svg
[docs]: https://docs.rs/wavegraph-guitar/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-guitar.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-guitar.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-guitar/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-guitar/LICENSE-MIT
