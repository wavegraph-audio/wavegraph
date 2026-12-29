# wavegraph-patterns

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Factory MIDI clips and saved pattern banks for WaveGraph's sequencers. The build compiles each selected
bank's sixteen Standard MIDI Files to 32 ticks per quarter note. A `Clip` borrows
its pitches and ordered note and controller events from the image without
allocating.

| Cargo feature | Factory material |
| --- | --- |
| `tb303-low`, `tb303-high` | Lower and upper 303 lines, independently selectable |
| `tr808`, `tr909` | Individual drum kits |
| `mono`, `organ`, `supersaw`, `wavetable` | Individual melodic banks |
| `sampler`, `house-m7` | Sampler phrases and House m7 chord stabs |
| `acid-rack` | Both 303 lines and both drum kits |
| `all-banks` | All ten playback banks and the complete WGS1 factory image |
| `song` | Saved scene memories and performance takes |
| `bank-sync` | Song records and factory fingerprints for exchanging bank edits |
| `phrases` | Import a clip into an owned `wavegraph_sequencer::Phrase` with `Clip::to_phrase()` |

Enable `phrases` alongside a bank feature to compose variations before playback.
For example, `Bank::Tr808.clip(0)` with `tr808` gives a borrowed drum clip.
Call `clip.to_phrase()?` to keep each strike, release, and rest in musical time.
Import and compile off the audio thread. The original bank remains unchanged.

`Bank` selects an instrument's factory clips. The `bank` module reads and
writes saved edits to those clips without allocation. It is available with
the default features. Each packed or sparse record addresses one sixteen-step
bar. `visit_bars` returns the original record bytes so an
editor can preserve bars it did not change. With `bank-sync`, two hosts can
identify the same factory image even if they select different playback banks.

The default build selects zero playback banks. For example, enable `tr808` to read
`Bank::Tr808.clip(0)`. Slot indices start at zero. To edit a factory clip,
replace its `.mid` in the shared source directory and rebuild the application.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

The factory MIDI includes arrangements from verytired's AfterBirth
AB-3389 under the [MIT License][afterbirth]. See the [factory MIDI
credits][credits] for the source of each pattern.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-patterns?logo=rust
[crate]: https://crates.io/crates/wavegraph-patterns
[docs-badge]: https://docs.rs/wavegraph-patterns/badge.svg
[docs]: https://docs.rs/wavegraph-patterns/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-patterns.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-patterns.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[afterbirth]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-patterns/midi/NOTICE.txt
[credits]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-patterns/midi/README.md
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-patterns/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-patterns/LICENSE-MIT
