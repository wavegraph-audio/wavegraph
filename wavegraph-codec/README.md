# wavegraph-codec

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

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
for the packet layout, PCM layout, and memory limits of each decoder.

Container readers check the format's length fields before reserving
memory. When implementing a reader, use `container::resize_bytes` for
a known packet size and `container::reserve_bytes` for a packet assembled
from several pieces. Pass the same total limit on every append. The
helpers return `Error::LimitError` if the packet exceeds the limit or
the allocator refuses the reservation.

The `dsp::mdct` entry points re-export the unwindowed inverse from
[`wavegraph-fft`](https://docs.rs/wavegraph-fft/). AAC and Vorbis choose the gain,
window transitions, and overlap. Both inverse entry points now return
`Result`. A layout error leaves every buffer unchanged. After a backend
failure the scratch may have changed, while output remains ready for
a retry. `dsp::ForwardFft` accepts an exclusive resource and
`dsp::ForwardPlans` binds ordinary plans to caller-owned scratch.
Bitstream-only users need no FFT.

## License

The MPEG tables and reference tests derive from WaveGraph's fork of
[Symphonia](https://github.com/pdeljanov/Symphonia). The container readers
adapt the audio subset of upstream Symphonia 0.6.1.
Copyright (c) 2019-2026 The Project Symphonia Developers.

Distributed under the [Mozilla Public License 2.0][mpl].

[crate-badge]: https://img.shields.io/crates/v/wavegraph-codec?logo=rust
[crate]: https://crates.io/crates/wavegraph-codec
[docs-badge]: https://docs.rs/wavegraph-codec/badge.svg
[docs]: https://docs.rs/wavegraph-codec/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-codec.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-codec.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[mpl]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-codec/LICENSE
