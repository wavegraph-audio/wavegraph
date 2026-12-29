# wavegraph-instrument

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A statically linked instrument interface for WaveGraph rack hosts. An instrument
crate exports an `InstrumentDefinition`. The definition names its signal ports,
clip note map, factory presets, controls, and faceplate. Calling `instantiate`
creates a separate processor for each track.

Implement `Instrument` for the voice or a rack adapter. It receives ordered,
frame-stamped events through `wavegraph_core::Process`. Capture the voice's
editable and sounding state in a fixed-size `Sound`. The host primes its
snapshot buffers before playback. The device encodes its own versioned sound
on save and restores it when the project opens. A device with external media
can store an asset reference in that sound.

Implement `Faceplate` for custom artwork or use `DialPanel` for a labeled row
of controls. Both layouts read the same snapshot. A control captures the
instance ID and native parameter on press and retains that target through
release or cancellation.

Expose each instrument's public parameters in `InstrumentDefinition::descriptors`.
Keep stable IDs and keys alongside the instrument's MIDI conversions. A panel
can use `Control::new` with the same descriptor and supply its own continuous
pointer scale. Multiple parameters can respond to one controller. For example,
CC75 changes three 909 decays, each with its own native edit and readback.

Override `Sound::state` if automation owns a parameter independently of the
saved program. A single `Snapshot::state` read then returns the base, effective
value, and owner together. The default reports the editable value as sounding.

The 303 reuses its WG-338 dial artwork. Wavetable shows a pitched instrument
with a shared dial panel. Both implementations live behind the instrument
crate's optional `catalog` feature.

[Host registration example](../wavegraph/src/catalog.rs) | [303](../instruments/wavegraph-303/src/catalog.rs) | [Wavetable](../instruments/wavegraph-wavetable/src/catalog.rs)

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-instrument?logo=rust
[crate]: https://crates.io/crates/wavegraph-instrument
[docs-badge]: https://docs.rs/wavegraph-instrument/badge.svg
[docs]: https://docs.rs/wavegraph-instrument/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-instrument.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-instrument.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-instrument/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-instrument/LICENSE-MIT
