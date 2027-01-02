# Changelog

## Unreleased

- Reserve ADTS packet storage fallibly before reading the access unit.

## 0.3.1 (2026-12-29)

- Read AAC-LC packets from ADTS streams with the `alloc` feature.
- Require Rust 1.101 for the FFT backend.

## 0.3.0 (2026-12-27)

- Decode mono and stereo AAC-LC access units to planar f32.
