# Changelog

## 0.3.1 (2026-12-27)

- Rebuild the Layer III bit reservoir after a seek with `prime_with_scratch`
  without running the synthesis filters on every preroll frame.

## 0.3.0 (2026-12-27)

- Decode MPEG Layer III frames to planar f32 with caller-owned scratch.
