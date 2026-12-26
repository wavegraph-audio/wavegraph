# wavegraph-codec

Shared packet decoding primitives for WaveGraph. This crate runs without
`std`, an allocator, or a codec registry. A host selects each decoder
independently. No decoder depends on a host, file system, or audio device.

| Feature | What it adds | Users |
| --- | --- | --- |
| Default | `AudioSpec`, errors, and a checked MSB-first bit reader | All codecs |
| `mpeg` | Static Huffman trees and a shared table of magnitudes raised to the 4/3 power | MP3 and AAC-LC |
| `dsp` | Inverse MDCT, FFT roots, and rotation tables with caller-owned storage | AAC-LC and Vorbis |

The packet API preserves source rates and channels. A frame count is the
number of samples **per channel**. Give each stream its own decoder to keep
predictor, reservoir, and overlap history separate. Reuse temporary buffers
between streams when their decode calls cannot overlap.

See the [codec guide](https://github.com/wavegraph-audio/wavegraph/tree/main/codecs)
for the packet and PCM layout of each decoder.

The transform and MPEG tables derive from the WaveGraph fork of Symphonia.
Copyright (c) 2019-2026 The Project Symphonia Developers.
Distributed under the [Mozilla Public License 2.0](LICENSE).
