# Changelog

## Unreleased

- Reserve space for each Layer III frame before copying its header.

## 0.3.2 (2026-12-29)

- Add a Layer III packet reader under `alloc`. Read Xing, Info, and
  VBRI headers and apply LAME delay and padding when trimming audio.
- Require Rust 1.101 for the FFT backend.

## 0.3.1 (2026-12-27)

- Rebuild the Layer III bit reservoir after a seek with `prime_with_scratch`
  without running the synthesis filters on every preroll frame.

## 0.3.0 (2026-12-27)

- Decode MPEG Layer III frames to planar f32 with caller-owned scratch.
