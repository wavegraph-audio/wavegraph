# wavegraph-vorbis

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Decode mono and stereo Vorbis I audio packets into caller-owned f32
planes. Keep the identification and setup packets separate. The comment
packet belongs to the metadata reader.

Use `VorbisBufferSizes::parse` and `VorbisBook::storage_requirements` to
size a `VorbisWorkspace` before calling `VorbisFrameDecoder::try_new`.
The setup packet remains borrowed for packed vector lookups. The decoder
supports up to 64 floors, mappings, and residues each, vector dimensions
up to 32, and codebook symbols up to 32,766. Sparse books may leave
higher slots unused. The const parameter bounds the space reserved for
floors, mappings, and residues.

A short run of equal codeword lengths can describe a large tree.
`storage_requirements` checks symbol indices and limits the combined
size of all descriptors and tree nodes to 16 MiB per stream.

With the optional `alloc` feature, `VorbisFrameDecoder::<64>::try_new_owned`
copies setup data and allocates buffers once. The 16 MiB budget also
covers the copied payload, eight-bit prefix tables, and up to 1 MiB of
expanded vectors. Tables that do not fit use packed lookups. The fixed
setup block and audio buffers are separate. An oversized setup or a
failed buffer reservation returns `Error::LimitError`.

Both constructors use the same synthesis path. After opening or
resetting, the first audio packet seeds the overlap and produces zero
frames. Supply planes of at least `max_frames()` samples even for this
first packet. The caller applies container end trimming.

Both constructors use software by default. To borrow a custom
`wavegraph_codec::dsp::ForwardFft` for one packet, pass it as the last
argument to `decode_into_with_fft`. It must accept both Vorbis window
lengths divided by four. A failed transform preserves both channels'
overlap and the caller's output, so `decode_into` can retry the same
packet in software.

## Workspace

For a long block of L samples, each channel keeps L/4 samples of
overlap. The remaining L/4 samples of the falling half are a mirror
image. The decoder finishes both channels' spectra before reusing
the residue and interleave buffers for the two inverse MDCT outputs.
It updates overlap only after both transforms succeed.

For stereo blocks of 256 and 2,048 samples, the sample, transform, and
partition buffers together use 45 KiB. Setup storage, codebooks, and
caller output planes are separate. The same sizes apply to borrowed
and owned storage. Previously allocated larger buffers remain valid.

To alternate streams, call `VorbisBufferSizes::parse_split` for each
identification packet. The first result sizes each stream's
`VorbisWorkspace` for `VorbisStreamDecoder::try_new`. Its partition
slice can be empty. Take the maximum of each length in the second
results for a single `VorbisScratch`. Lend it to `decode_with_scratch`
or `decode_with_scratch_and_fft` for the duration of one packet.

With the stereo sizes above, two streams use 15 KiB each plus 30 KiB
of shared scratch. Concurrent decoding requires separate scratch.

## License

Adapted from WaveGraph's fork of [Symphonia](https://github.com/pdeljanov/Symphonia).
Copyright (c) 2019-2026 The Project Symphonia Developers.

Distributed under the [Mozilla Public License 2.0][mpl].

[crate-badge]: https://img.shields.io/crates/v/wavegraph-vorbis?logo=rust
[crate]: https://crates.io/crates/wavegraph-vorbis
[docs-badge]: https://docs.rs/wavegraph-vorbis/badge.svg
[docs]: https://docs.rs/wavegraph-vorbis/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-vorbis.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-vorbis.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[mpl]: https://github.com/wavegraph-audio/wavegraph/blob/main/codecs/wavegraph-vorbis/LICENSE
