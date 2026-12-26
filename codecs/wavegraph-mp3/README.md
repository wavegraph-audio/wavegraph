# wavegraph-mp3

Decode one MPEG Layer III frame at a time into native-rate, planar `f32` PCM.
The decoder is `no_std`, forbids unsafe code, and needs no allocator. Its
only runtime dependency is `wavegraph-codec`. The build host uses `libm`
to generate immutable coefficients and the magnitude table shared with AAC.

| Profile | Sample rates (Hz) | Frames per channel |
| --- | --- | --- |
| MPEG-1 | 32,000, 44,100, 48,000 | 1,152 |
| MPEG-2 | 16,000, 22,050, 24,000 | 576 |
| MPEG-2.5 | 8,000, 11,025, 12,000 | 576 |

## Decoding

Keep one `Mp3FrameDecoder::new()` per stream. Place it in static storage
on small stacks. At a known frame boundary, pass the first four bytes to
`Mp3FrameInfo::parse`. Its `frame_len` includes those four bytes, any CRC,
and padding. Its `spec` gives the sample rate and channel count.

Pass the complete frame, one output plane per channel, and at least
`Mp3FrameDecoder::SCRATCH_LEN` floats to `decode_with_scratch`. It returns
the number of untrimmed PCM frames written per channel. The decoder checks
both output and scratch capacity before changing state, so the same frame
can be retried with larger buffers.

Two granules x two channels x 576 spectral lines require 2,304 temporary
floats (9,216 bytes). Streams that decode in turn can share that storage.
For example, a deck with a 4,608-sample PCM plane can lend its unused tail
after sample 1,151. The bit reservoir and both synthesis histories remain
private to each decoder.

## Stream boundaries

The first decoded packet fixes the rate and channel count. Bitrate may
change between packets. After a seek, call `reset()` and decode enough
preceding frames to rebuild the reservoir and filter histories. Use a new
decoder for a different signal format. Missing reservoir data silences
the affected spectral granules.

The caller handles tags, framing, seeking, gapless trimming, and sample
rate conversion. Free-format streams are unsupported. The decoder skips
the optional CRC without verifying it and applies no de-emphasis.

## Source and license

The Layer III decoder and coefficient generator are adapted from the
[WaveGraph fork of Symphonia](https://github.com/wavegraph-audio/symphonia/tree/2c4a45d2d4e48114c9d9a9df94961b3f9e9db04e/symphonia-bundle-mp3).
Copyright (c) 2019-2026 The Project Symphonia Developers.
Distributed under the [Mozilla Public License 2.0](LICENSE).
