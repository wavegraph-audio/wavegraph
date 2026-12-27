# Changelog

## 0.3.0 (2026-12-27)

- Add `FixedKarplusStrong::resample` for fractional playback and continuous
  pitch changes while a string rings. Share one `StringPitch` across
  strings with different tunings.
- Add `FixedKarplusStrong::pluck_weighted` for a variable two-tap
  feedback filter on short strings.

- Add `FixedKarplusStrong` for movable voices with inline string storage.

- Add caller-owned delay lines, comb and allpass filters, a plucked-string
  resonator, and a bidirectional waveguide.
