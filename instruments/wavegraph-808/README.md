# wavegraph-808

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Six synthesized drum voices for WaveGraph, modeled on the Roland TR-808.
A strike excites a ringing circuit or opens an envelope on a continuous
sound source. The voices meet at one mono output, with a dry tap for each.

## Follow a strike

| Voice | MIDI key | Dry outlet | From the circuit to the sample |
| --- | ---: | ---: | --- |
| Kick | 36 | 1 | A pulse sets a bridged-T network ringing. [See why the next hit can soften the bass][kick]. |
| Snare | 38 | 2 | Two resonators make the head. A separate envelope lets noise through for the wires. [Follow Tone and Snappy][snare]. |
| Closed hi-hat | 42 | 3 | Six square waves run continuously. The closed hat takes their bright, filtered mix. [Trace the metal source][metal]. |
| Open hi-hat | 46 | 4 | The same mix rings longer until a closed hit shortens its envelope. [Follow the choke circuit][hats]. |
| Handclap | 39 | 5 | A burst train and a slower envelope shape the same filtered noise. [Follow one trigger through four attacks][clap]. |
| Cowbell | 56 | 6 | The bell borrows two oscillators from the hats. [Trace the 540.5 and 800 Hz pair into the band-pass][cowbell]. |

Start with the [Roland voicing diagram, p. 7][service]. Each voice's rustdoc
connects its part of the drawing to the Rust. For an audible example,
[listen to one kick, then two pairs at the same velocity][audio]. Moving the
second strike by 10 ms changes how much bass rings out. The [shared
percussion module][percussion] derives the resonator and filter equations.

## Play the kit

The [playable Rust example][docs] renders the mix and an isolated kick for a
sidechain. The [kit wiring][kit] covers graph clocks, frame-stamped strikes,
accent, dry stems, and standalone voices. To explore the docs locally, run
`cargo doc -p wavegraph-808 --all-features --open`.

## Rewire the 808

Open [tr808.wg][wiring]. Start with MIDI key 46 at the bottom. The note
patch sends its velocity to `OpenHat`. The `Tr808` patch exports the same
voice's dry audio as `OpenHat` on outlet 4. Follow `metal.open` into
`MetalSection` to see what excites that drum.

```text
connect bank.hats closed.in
connect bank.hats open.in
connect bank.pair bell.in
```

Both hats hear the sum of six free-running square waves. The cowbell
hears two of them. To give the open hat the bell's more pitched sound,
change the second cable to `connect bank.pair open.in` and rebuild.
The closed hat still hears all six oscillators. All three voices still
share one clock and one set of oscillator phases.

Each drum and the metal bank can run independently as a Rust `Process`.
The [build script][build] compiles the same WGL into direct calls for
the kit. The [wiring test][test] runs the bytecode with seven independent
processes and compares the dry samples against those calls.

The Rust kit handles the common accent, simultaneous hat strikes, and
the output circuit. It sums all six PCM16 stems in a 32-bit accumulator
before clipping once. The FM-1 renders independent drums in spans of
up to 32 frames and shares the metal taps within each frame. The dry
kick goes to the sidechain before clipping. A cable needs no extra
block of audio or runtime patch interpreter.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[wiring]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-808/tr808.wg
[build]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-808/patch.rs
[test]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-808/tests/kit.rs
[service]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-808_service_notes.pdf#page=7
[audio]: https://raw.githubusercontent.com/wavegraph-audio/wavegraph/main/instruments/wavegraph-808/media/kick-retriggers.flac
[kick]: https://docs.rs/wavegraph-808/latest/wavegraph_808/struct.BassDrum.html#why-the-second-kick-can-get-softer
[snare]: https://docs.rs/wavegraph-808/latest/wavegraph_808/struct.SnareDrum.html#head-and-wires
[metal]: https://docs.rs/wavegraph-808/latest/wavegraph_808/struct.Metal.html#one-metal-source-for-the-hats-and-cowbell
[hats]: https://docs.rs/wavegraph-808/latest/wavegraph_808/struct.HiHat.html#why-an-open-hat-closes
[clap]: https://docs.rs/wavegraph-808/latest/wavegraph_808/struct.HandClap.html#four-attacks-and-a-tail
[cowbell]: https://docs.rs/wavegraph-808/latest/wavegraph_808/struct.Cowbell.html#from-the-oscillator-pair-to-the-bell
[kit]: https://docs.rs/wavegraph-808/latest/wavegraph_808/struct.Tr808.html#from-trigger-to-outlets
[percussion]: https://docs.rs/wavegraph-voices/latest/wavegraph_voices/percussion/
[crate-badge]: https://img.shields.io/crates/v/wavegraph-808?logo=rust
[crate]: https://crates.io/crates/wavegraph-808
[docs-badge]: https://docs.rs/wavegraph-808/badge.svg
[docs]: https://docs.rs/wavegraph-808/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-808.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-808.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-808/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-808/LICENSE-MIT
