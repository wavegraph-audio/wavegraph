# wavegraph-flac

Decode one [FLAC frame](https://www.rfc-editor.org/rfc/rfc9639) at a time
in safe `no_std` Rust. The caller supplies the compressed bytes and one
signed 32-bit output plane per channel. Decoding uses no allocator.

Parse the 34-byte STREAMINFO payload once and keep the decoder for the
stream. Give each plane room for `block_len_max` samples. The last frame
can be shorter. Read only the returned length from each plane.

```rust
use wavegraph_flac::{FlacFrameDecoder, FlacStreamInfo};
use wavegraph_codec::Result;

fn decode_stereo(
    streaminfo: &[u8],
    frame: &[u8],
    left: &mut [i32],
    right: &mut [i32],
) -> Result<usize> {
    let info = FlacStreamInfo::parse(streaminfo)?;
    let mut decoder = FlacFrameDecoder::try_new(&info)?;
    decoder.decode_into(frame, &mut [left, right])
}
```

Samples are left-aligned. A 24-bit sample has eight zero low bits.
The decoder supports one to eight channels, 4 to 32 bits per sample,
and stereo differences up to 33 bits. It checks the header CRC-8 and
frame CRC-16 and rejects extra bytes after the frame. The caller locates
frame boundaries, manages seeking, and can use `FlacStreamInfo::md5`
to verify the entire stream.

The Rice decoder reads the first few bytes of a partition separately
so it can refill the bit cache with aligned 32-bit loads. Packets
may start at any address. The checked reader handles long codes
and partial words at the end of the packet.

On the FM-1, `--cfg pi32v2_dsp` selects the AC791N's signed 32 x 32
multiply-accumulates for the 32-tap kernel used by LPC orders 13 to 32.
The [FM-1 dot benchmark](https://docs.rs/crate/pi32v2/0.3.0) favored
unrolled Rust through 12 taps. All paths retain the full sum until the
prediction shift.

`FlacFrameDecoder` keeps eight bytes per stream. It checks the output
planes before writing and borrows each frame prefix in place. Samples up
to 32 bits use the output plane for prediction. Only a 33-bit stereo
difference needs a separate history of up to 32 `i64` samples. One
helper handles this case for all three stereo assignments.

The decoder and synthetic test streams are adapted from WaveGraph's
[Symphonia fork](https://github.com/wavegraph-audio/symphonia) under
the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/).
