# wavegraph-alac

Allocation-free Apple Lossless decoding for one through eight channels.
Pass the track's ALAC magic cookie to `AlacFrameDecoder::try_new` and one
demultiplexed packet per `decode_into` call. Each caller-owned plane receives
signed, left-aligned i32 samples. The decoder accepts up to 65,536 samples
per channel per packet. Its predictors use the output as history and read
separately stored low bits directly from the input. Seeking requires no
previous packets. The container layer handles priming and padding.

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

The decoder, Apple audio configuration parser, and synthetic test stream
are adapted from WaveGraph's [Symphonia fork](https://github.com/wavegraph-audio/symphonia)
under the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/).
