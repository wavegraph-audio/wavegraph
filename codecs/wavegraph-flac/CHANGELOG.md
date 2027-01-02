# Changelog

## Unreleased

- Reserve native and Ogg header storage and frame buffers fallibly.
  Limit frame lookahead growth to the stream bound plus one header.

## 0.3.1 (2026-12-29)

- Read native and Ogg FLAC streams with the `alloc` feature.

## 0.3.0 (2026-12-27)

- Decode native FLAC frames to left-aligned planar i32.
