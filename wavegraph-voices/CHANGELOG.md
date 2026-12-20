# Changelog

## Unreleased

### Added

- Share the subtractive voice, sine lookup, filter, and percussion sources
  formerly provided by `wavegraph-monosynth`.
- Share the keyboard, voice allocation, and event rendering code formerly
  provided by `wavegraph-polysynth`.
- Extract one-shot PCM playback from `wavegraph-sampler` so the 909 can
  use the same playback cursor directly. The sampler still exports
  `Sampler` and `StereoSampler` under their original names.
