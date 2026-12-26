# wavegraph-aac

Allocation-free, mono or stereo AAC-LC decoding with 1,024 samples per
channel per access unit. Supply MPEG-4 AudioSpecificConfig or an empty
slice and the sample rate and channel count from ADTS. Pass only the raw
AAC payload to `decode_into`. The container layer owns header parsing,
priming, and padding. Call `reset` after seeking. Each channel has its own
overlap history and caller-owned f32 output plane.

Keep one decoder per stream so successive frames share overlap history.
For 44.1 kHz stereo, the two-byte AudioSpecificConfig selects both the
rate and the channel layout.

```rust
use wavegraph_aac::AacFrameDecoder;
use wavegraph_codec::Result;

fn decode_track(packets: &[&[u8]]) -> Result<()> {
    let mut decoder = AacFrameDecoder::try_new(&[0x12, 0x10], 0, 0)?;
    let mut left = [0.0; 1024];
    let mut right = [0.0; 1024];
    for packet in packets {
        let frames = decoder.decode_into(packet, &mut [&mut left, &mut right])?;
        assert_eq!(frames, 1024);
        // Consume the left and right samples before decoding the next packet.
    }
    Ok(())
}
```

The decoder keeps transform scratch inline. The host build script generates
read-only windows, scale factors, and FFT and IMDCT tables. There is no
runtime heap or standard library dependency. HE-AAC, program configuration
elements, and 960-sample frames are unsupported.

The decoder and synthetic test streams are adapted from WaveGraph's
[Symphonia fork](https://github.com/wavegraph-audio/symphonia), including
code by Kostya Shishkov originally written for NihAV. Distributed under
the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/).
