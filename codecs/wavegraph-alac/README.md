# wavegraph-alac

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Allocation-free Apple Lossless decoding for one through eight channels.
Pass the track's ALAC magic cookie to `AlacFrameDecoder::try_new` and one
demultiplexed packet per `decode_into` call. Each caller-owned plane receives
signed, left-aligned i32 samples. The decoder accepts up to 65,536 samples
per channel per packet. Its predictors use the output as history and read
separately stored low bits directly from the input. Seeking requires no
previous packets. The container layer handles priming and padding.

For a channel pair, both predictor headers precede the residuals.
The decoder saves their bit positions and loads each channel's taps
into the same 31-entry (124-byte) array on the stack. Each tap starts
as a signed 16-bit value and adapts in 32-bit precision. After checking
all output lengths, the decoder borrows just the planes of the current
element in speaker order.

```rust
use wavegraph_alac::AlacFrameDecoder;
use wavegraph_codec::Result;

fn decode_stereo(
    cookie: &[u8],
    packet: &[u8],
    left: &mut [i32],
    right: &mut [i32],
) -> Result<usize> {
    let mut decoder = AlacFrameDecoder::try_new(cookie)?;
    decoder.decode_into(packet, &mut [left, right])
}
```

## License

The decoder, Apple audio configuration parser, and synthetic test stream
are adapted from WaveGraph's fork of [Symphonia](https://github.com/pdeljanov/Symphonia).

Distributed under the [Mozilla Public License 2.0][mpl].

[crate-badge]: https://img.shields.io/crates/v/wavegraph-alac?logo=rust
[crate]: https://crates.io/crates/wavegraph-alac
[docs-badge]: https://docs.rs/wavegraph-alac/badge.svg
[docs]: https://docs.rs/wavegraph-alac/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-alac.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-alac.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[mpl]: https://github.com/wavegraph-audio/wavegraph/blob/main/codecs/wavegraph-alac/LICENSE
