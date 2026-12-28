# Changelog

## 0.3.0 (2026-12-27)

### Added

- Support `Process::try_reset` on mono and stereo one-shots. A reset
  stops playback and retains the clip for the next trigger.

- Share the subtractive voice, sine lookup, filter, and percussion sources
  formerly provided by `wavegraph-monosynth`.
- Share the keyboard, voice allocation, and event rendering code formerly
  provided by `wavegraph-polysynth`.
- Extract one-shot PCM playback from `wavegraph-sampler` so the 909 can
  use the same playback cursor directly. The sampler still exports
  `Sampler` and `StereoSampler` under their original names.
