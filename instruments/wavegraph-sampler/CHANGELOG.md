# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Re-export `Sampler` and `StereoSampler` from the shared one-shot players
  in `wavegraph-voices`. Stereo playback still requires the `stereo` feature.

- Compile mono and stereo pitched voices from `sampler.wg`. Share the
  playback path and bypass the tone graph for settled dry notes.
- Stream lossless WGR1 one-shots with `Sampler::from_rice` under the
  existing `packed-pcm` feature.

## 0.2.0 (2026-12-12)

### Changed

- Use the packed and predictive PCM1 cursors from `fm1-assets` 0.2.1.
  The optional `packed-pcm` feature now requires Rust 1.95. Other features
  still support Rust 1.88.

## 0.1.1 (2026-12-08)

### Added

- Add an optional `stereo` feature for one-shot and pitched playback of
  interleaved PCM16 clips through separate left and right signal outlets.

### Changed

- **[BREAKING]** `Clip<'a>` and `PitchedSampler<'a>` are now type aliases
  for `ChannelClip<'a, 1>` and `ChannelSampler<'a, 1>`. Mono callers can
  keep their existing imports and constructors. The stereo aliases use the
  same types with two channels.

## 0.1.0 (2026-12-01)
Initial release
