# Changelog

## 0.3.1 (2026-12-29)

- Read Ogg Vorbis packets and derive end trimming from page granule
  positions with the `alloc` feature.
- Require Rust 1.101 for the FFT backend.

## 0.3.0 (2026-12-27)

- Decode mono and stereo Vorbis I packets with borrowed or owned storage.
