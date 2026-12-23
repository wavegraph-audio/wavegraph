# wavegraph-envelopes

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Sample-clocked ADSR and multistage linear envelopes for amplitude, pitch, and
filter modulation. Both run without allocation or dependencies. Prepare the
timing once per patch and keep an envelope per voice.

## ADSR

Attack is linear. Decay and release use quadratic curves that reach their
targets on the final frame.

```rust
use wavegraph_envelopes::adsr::{Adsr, Envelope};

let patch = Adsr { attack_us: 2_000, decay_us: 0, sustain_percent: 100, release_us: 2_000 };
let timing = patch.at_sample_period(1.0 / 1000.0);
let mut voice = Envelope::IDLE;
voice.gate_on(&timing);
assert_eq!(voice.advance(&timing), 0.5);
assert_eq!(voice.advance(&timing), 1.0);
voice.gate_off(&timing);
assert_eq!(voice.advance(&timing), 0.25);
assert_eq!(voice.advance(&timing), 0.0);
assert!(voice.is_idle());
```

For a live edit, prepare the new timing and call `voice.retime(&old, &new)`
for each voice before its next sample. Each voice continues from its current
gain. Reopening the gate during release attacks from the tail. Assign
`Envelope::IDLE` before gating on to start a fresh strike from silence.

For a span without events, `advance_if_constant(&timing, frames)` can
skip a flat decay or sustain. If it returns true, use the current level
for the whole span. The clock has already advanced. If it returns false,
the state is unchanged and the caller must advance one sample at a time.

When the output is inaudible, `advance_by(&timing, frames)` skips
intermediate levels even on a moving ramp. For example, a filter can
finish releasing after the amplitude envelope reaches silence.

## Multistage linear envelopes

`linear::Timing<N>` holds `N` key-down ramps, each with its own duration in
frames and target level. The last level holds until key-up, when a separate
release ramps to zero. A strike always starts at zero. Each voice latches the
duration and target when it enters a segment, so a patch edit takes effect
at the next segment boundary.

Hoover uses `Timing::mks50` to convert the four time and three level controls
of the Alpha Juno / MKS-50 into this format. T1, T2, and T3 reach L1, L2,
and L3. T4 releases from the current level, even halfway through a sweep.

```rust
use wavegraph_envelopes::linear::{Envelope, Timing};

let timing = Timing::mks50([0, 0, 0, 127], [32, 96, 127], 1.0 / 48_000.0);
let mut voice = Envelope::IDLE;
voice.strike(&timing);
assert_eq!(voice.held_level(), Some(1.0));
voice.release(&timing);
assert!(voice.advance(&timing) < 1.0);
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

[crate-badge]: https://img.shields.io/crates/v/wavegraph-envelopes?logo=rust
[crate]: https://crates.io/crates/wavegraph-envelopes
[docs-badge]: https://docs.rs/wavegraph-envelopes/badge.svg
[docs]: https://docs.rs/wavegraph-envelopes/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-envelopes.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-envelopes.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-envelopes/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-envelopes/LICENSE-MIT
