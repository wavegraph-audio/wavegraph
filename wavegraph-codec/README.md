# wavegraph-codec

Shared packet decoding primitives for WaveGraph. This crate runs without
`std`, an allocator, or a codec registry. A host selects each decoder
independently. No decoder depends on a host, file system, or audio device.

| Feature | What it adds | Users |
| --- | --- | --- |
| Default | `AudioSpec`, `PcmFormat`, `IntoPcm16`, errors, and a checked MSB-first bit reader | All codecs |
| `alloc` | Byte sources, packet readers, ID3, Xiph metadata, Ogg pages, and ISO MP4 | File and stream readers |
| `mpeg` | Static Huffman trees and a shared table of magnitudes raised to the 4/3 power | MP3 and AAC-LC |
| `dsp` | Unwindowed inverse MDCT and caller-owned tables from `wavegraph-fft` (Rust 1.101+) | AAC-LC and Vorbis |

The packet API preserves source rates and channels. A frame count is the
number of samples **per channel**. Give each stream its own decoder to keep
predictor, reservoir, and overlap history separate. Reuse temporary buffers
between streams when their decode calls cannot overlap.

See the [codec guide](https://github.com/wavegraph-audio/wavegraph/tree/main/codecs)
for the packet and PCM layout of each decoder.

The `dsp::mdct` entry points re-export the unwindowed inverse from
[`wavegraph-fft`](https://docs.rs/wavegraph-fft/0.3.0/). AAC and Vorbis choose the gain,
window transitions, and overlap. Both inverse entry points now return
`Result`. A layout error leaves every buffer unchanged. After a backend
failure the scratch may have changed, while output remains ready for
a retry. `dsp::ForwardFft` accepts an exclusive resource and
`dsp::ForwardPlans` binds ordinary plans to caller-owned scratch.
Bitstream-only users need no FFT.

The MPEG tables and reference tests derive from the WaveGraph fork of Symphonia.
The container readers adapt the audio subset of upstream Symphonia 0.6.1.
Copyright (c) 2019-2026 The Project Symphonia Developers.
Distributed under the [Mozilla Public License 2.0](LICENSE).
