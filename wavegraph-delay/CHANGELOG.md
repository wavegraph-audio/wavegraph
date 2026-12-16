# Changelog

## 0.2.0 (2026-12-15)

- Add caller-owned delay lines, comb and allpass filters, a plucked-string
  resonator, and a bidirectional waveguide.
- Add `FixedKarplusStrong` for movable voices with inline string storage.
  Use `FixedKarplusStrong::pluck_weighted` to adjust the two-tap feedback
  filter for short strings.
