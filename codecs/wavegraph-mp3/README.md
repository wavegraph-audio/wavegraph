# wavegraph-mp3

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Decode one MPEG Layer III frame at a time into native-rate, planar `f32` PCM.
The decoder is `no_std`, forbids unsafe code, and needs no allocator.
It uses `wavegraph-codec` for bitstream decoding and `bytemuck` to borrow
unused output samples as bytes. The build host uses `libm` to generate
immutable coefficients and the magnitude table shared with AAC.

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

Only the last 511 unread bytes can be referenced by another packet.
When a packet needs them, the decoder joins them to its main data in
the first 576 samples of the output plane. Short blocks reuse each
granule's output for window reordering. Synthesis then overwrites
the entire granule. Callers can leave the output and scratch buffers
uncleared between calls.

The synthesis filter stores the 32 independent DCT values per time
slot and reconstructs their mirrors while applying the window. For 16
slots and two channels this saves 4,096 bytes per stereo decoder.

The hybrid filter stores nine floats and a window tag per subband.
Long blocks mirror nine IMDCT values. Short blocks retain six samples
where two windows overlap and three values for the last taper. Each
of 64 channel/subband pairs uses 40 bytes instead of 72, saving
2,048 bytes per stereo decoder without reducing sample precision.

## Smaller magnitude table

The default decoder shares all 8,207 values of `q^(4/3)` with AAC.
Enable `compact-pow43` to retain only the first 257 values (1,028 bytes).
For magnitudes above 256, the decoder rescales by powers of eight and
interpolates three neighboring entries. The test checks every such
magnitude against a double-precision power to within 1 ppm. This bound
applies to the magnitude before synthesis. PCM can differ from the
default decoder. A binary that also decodes AAC can still link the full
table.

## Cosine transforms

[wavegraph-fft](https://docs.rs/wavegraph-fft/) supplies the six- and 18-point
DCT-IV kernels and the 32-point synthesis DCT-II. The decoder keeps
the MPEG windows, overlap history, and polyphase synthesis filter.

The ordinary `decode_with_scratch` path always uses the scaled 18-point
transform. Pass a custom 18-point DCT-IV to `decode_with_dct4` for a
single frame. With `fft-dct` enabled, pass `wavegraph_mp3::fft_dct4`
explicitly to use the nine-point complex FFT for 36-sample IMDCT windows.
It packs nine complex pairs on the stack and shares a read-only plan.
The transform normalization and overlap rule are unchanged. Floating-point
rounding can change the low bits of the PCM. The feature is independent
of `compact-pow43` and leaves short blocks and the synthesis DCT-II alone.

## Stream boundaries

The first decoded packet fixes the rate and channel count. Bitrate may
change between packets. After a seek, call `reset()` and decode enough
preceding frames to rebuild the reservoir and filter histories. Use a new
decoder for a different signal format. Missing reservoir data silences
the affected spectral granules.

For discarded seek preroll, `prime_with_scratch` rebuilds compressed
history without generating PCM. Pass `Mp3FrameDecoder::PRIME_SCRATCH_LEN`
floats. After the reservoir covers all back-references, decode two full
granules normally before using output. This takes one MPEG-1 packet or
two MPEG-2/2.5 packets. Ordinary sequential playback needs no priming.

The caller handles tags, framing, seeking, gapless trimming, and sample
rate conversion. Free-format streams are unsupported. The decoder skips
the optional CRC without verifying it and applies no de-emphasis.

## License

The Layer III decoder and coefficient generator are adapted from
`symphonia-bundle-mp3` in WaveGraph's fork of [Symphonia](https://github.com/pdeljanov/Symphonia)
at commit `2c4a45d2d4e48114c9d9a9df94961b3f9e9db04e`.
Copyright (c) 2019-2026 The Project Symphonia Developers.

Distributed under the [Mozilla Public License 2.0][mpl].

[crate-badge]: https://img.shields.io/crates/v/wavegraph-mp3?logo=rust
[crate]: https://crates.io/crates/wavegraph-mp3
[docs-badge]: https://docs.rs/wavegraph-mp3/badge.svg
[docs]: https://docs.rs/wavegraph-mp3/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-mp3.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-mp3.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[mpl]: https://github.com/wavegraph-audio/wavegraph/blob/main/codecs/wavegraph-mp3/LICENSE
