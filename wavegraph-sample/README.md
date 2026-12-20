# wavegraph-sample

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

WaveGraph instruments render to `i16`, `u16`, `I24`, `i32`, `f32`, or `f64`.
The FM-1 mixer stores each signed 24-bit sample in one native `i32` word.
This crate needs only `core`, with no dependencies, allocator, or feature flags.

## Choose the input scale

Use `FromSample` or `Sample::to_sample` to preserve the level of a signal
across formats. Signed PCM and floats have zero at silence. Unsigned PCM16
has silence at 32768. Floats use normalized amplitudes.

```rust
use wavegraph_sample::{FromSample, I24, Sample};

let half = I24::from_sample(0.5_f32);
assert_eq!(half.inner(), 1 << 22);
assert_eq!(half.to_sample::<i16>(), 1 << 14);
assert_eq!(I24::from_sample(1.0_f32), I24::MAX);
```

Use `I24::from_pcm_i32` for a sum already in 24-bit units. It clips at
the output rails without shifting the signal. Accumulate in a wider type
and clip once at the output. For floats in PCM units, use
`I24::from_pcm_f32` or `pcm16_from_f32`.

```rust
use wavegraph_sample::{FromSample, I24};

assert_eq!(I24::from_pcm_i32(256).inner(), 256);
assert_eq!(I24::from_sample(256_i32).inner(), 1);
assert_eq!(I24::from_pcm_f32(-1.75).inner(), -1);
```

## Migrating from 0.1

Version 0.1 was a fork of [RustAudio's `dasp_sample`][source]. Version 0.2
focuses on WaveGraph's renderers, mixer, and audio drivers.

| In 0.1 | In 0.2 |
| --- | --- |
| `S::from_sample_(x)` or `Sample::from_sample(x)` | Import `FromSample` and use `S::from_sample(x)` |
| `S: ToSample<T>` | `T: FromSample<S>` |
| `types::i24::MIN`, `types::i24::MAX` | `I24::MIN`, `I24::MAX` |
| `Sample::EQUILIBRIUM` | `Sample::SILENCE` |
| `I24::from(word)` | Choose checked `I24::new` or clipping `I24::from_pcm_i32` |
| `sample.mul_amp(gain)` | Convert to float, apply gain, and convert back |

Remove the `std` feature from dependency declarations. Projects using
`fm1-audio` 0.2 need 0.2.3 or later in that series so the driver and
graph share one `I24` type. With `fm1-audio` 0.3, borrow the underlying
Q23 words with `I24::as_i32_slice`. This keeps one DAC step equal to 1.
Converting to full-scale PCM32 with `to_sample::<i32>()` would multiply
each sample by 256.

## License

Copyright (c) 2016 RustAudio Developers and (c) 2026 WaveGraph Developers.

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-sample?logo=rust
[crate]: https://crates.io/crates/wavegraph-sample
[docs-badge]: https://docs.rs/wavegraph-sample/badge.svg
[docs]: https://docs.rs/wavegraph-sample/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-sample.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-sample.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[source]: https://github.com/RustAudio/dasp/tree/d0892971a3b72dee9b3ff0d16f94b0962605e858/dasp_sample
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-sample/LICENSE-MIT
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-sample/LICENSE-APACHE
