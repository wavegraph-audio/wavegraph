# Changelog

## Unreleased

- Reserve packet, header, and text buffers fallibly. Cap incremental
  growth at the format limit while reusing packet storage.
- Limit MP4 index storage to 32 MiB across media extents, fragment
  locations, and the current segment's chunk and sample size tables.

## 0.3.1 (2026-12-29)

- Add the optional `alloc` feature for packet readers, track metadata,
  and gapless trimming. Share MP4, Ogg, ID3, and Xiph parsing across
  decoders.
- Expose PCM format information. The optional `dsp` feature now
  requires Rust 1.101 through `wavegraph-fft`.

## 0.3.0 (2026-12-27)

- Read packet bits in most-significant-bit order and report audio
  formats and decoding errors without allocating.
- Enable `mpeg` for the Huffman trees and magnitude table shared by
  MP3 and AAC-LC.
- Enable `dsp` for the inverse MDCT used by AAC-LC and Vorbis.
