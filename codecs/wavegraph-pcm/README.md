# wavegraph-pcm

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Convert interleaved integer, IEEE floating-point, and G.711 samples
to interleaved signed 16-bit PCM in safe `no_std` Rust. The caller owns
both buffers. No allocation, resampling, or channel mixing is required.

```rust
use wavegraph_codec::AudioSpec;
use wavegraph_pcm::{PcmFormat, PcmFrameDecoder};

let spec = AudioSpec { rate: 44_100, channels: 2 };
let mut decoder = PcmFrameDecoder::try_new(PcmFormat::U8, spec, None)?;
let mut out = [0; 4];
let frames = decoder.decode_into(&[0, 128, 255, 64], &mut out)?;
assert_eq!(frames, 2);
assert_eq!(out, [i16::MIN, 0, 32512, -16384]);
# Ok::<(), wavegraph_codec::Error>(())
```

Integer samples occupy 8, 16, 24, or 32 bits, signed or unsigned.
Shorter valid fields are left-aligned in the container, as in WAV
and AIFF. Floating-point samples use 32 or 64 bits. All multibyte
formats support both byte orders. A-law and mu-law use one byte each.

The decoder stores the sample rate, format, and checked frame width in
12 bytes on 32-bit targets. It derives the channel count from the frame
width and the number of bytes per sample when queried.

## License

Adapted from [Symphonia](https://github.com/pdeljanov/Symphonia).
The Sun Microsystems notice for the G.711 routines is in the source.

Distributed under the [Mozilla Public License 2.0][mpl].

[crate-badge]: https://img.shields.io/crates/v/wavegraph-pcm?logo=rust
[crate]: https://crates.io/crates/wavegraph-pcm
[docs-badge]: https://docs.rs/wavegraph-pcm/badge.svg
[docs]: https://docs.rs/wavegraph-pcm/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-pcm.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-pcm.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[mpl]: https://github.com/wavegraph-audio/wavegraph/blob/main/codecs/wavegraph-pcm/LICENSE
