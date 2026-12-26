# wavegraph-vorbis

Decode mono and stereo Vorbis I audio packets into caller-owned f32
planes. Keep the identification and setup packets separate. The comment
packet belongs to the metadata reader.

Use `VorbisBufferSizes::parse` and `VorbisBook::storage_requirements` to
size a `VorbisWorkspace` before calling `VorbisFrameDecoder::try_new`.
The setup packet remains borrowed for packed vector lookups. The decoder
supports up to 64 floors, mappings, and residues each, vector dimensions
up to 32, and codebook symbols up to 32,766. The const parameter bounds
the space reserved for floors, mappings, and residues.

With the optional `alloc` feature, `VorbisFrameDecoder::<64>::try_new_owned`
copies setup data and allocates buffers once. It caches eight-bit codebook
prefixes and expands up to 1 MiB of vector tables. Larger tables use the
same packed lookups as the borrowed decoder. Both constructors use the
same synthesis path. After opening or resetting, the first audio packet
seeds the overlap and produces zero frames. Supply planes of at least
`max_frames()` samples even for this first packet. The caller applies
container end trimming.

Adapted from the WaveGraph Symphonia fork under the
[Mozilla Public License 2.0](LICENSE).
Copyright (c) 2019-2026 The Project Symphonia Developers.
