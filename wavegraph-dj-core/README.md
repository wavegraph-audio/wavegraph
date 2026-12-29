# wavegraph-dj-core

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Shared `no_std` deck logic for WaveGraph DJ and DJFM.

`Cues` tracks a master cue and eight hot cues. The host supplies frame
positions and applies each returned `Jump` to its playback engine.
`DeckFocus` follows changes in playback across two decks.

Use `decimate::Decimator` to reduce the sample rate of PCM16 streams
by a factor of two or four. Keep its filter state across packets.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-dj-core?logo=rust
[crate]: https://crates.io/crates/wavegraph-dj-core
[docs-badge]: https://docs.rs/wavegraph-dj-core/badge.svg
[docs]: https://docs.rs/wavegraph-dj-core/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-dj-core.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-dj-core.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dj-core/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dj-core/LICENSE-MIT
