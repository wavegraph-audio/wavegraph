# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Open the default output device with `cpal::Host::for_default_output`
  without probing unrelated devices.

## 0.2.0 (2026-12-12)

### Added

- Expose `wavegraph_audio::media` with opt-in file decoding features for MP3,
  WAV, AIFF, Ogg Vorbis, FLAC, AAC-LC, and Apple Lossless.

## 0.1.1 (2026-12-04)

### Changed

- Use the `cpal` feature for playback and capture through CoreAudio on macOS
  14.2 or later, ALSA on 64-bit Linux, and WASAPI on Windows. On macOS, the
  existing `coreaudio` feature and module now use CPAL in place of SDL3.
- Use a preallocated sinc resampler when the graph and device sample rates
  differ. Conversion runs outside the device callback so the graph can keep
  its own sample rate and 128-frame stereo blocks.
- Raise the minimum supported Rust version from 1.88 to 1.95.

## 0.1.0 (2026-12-01)
Initial release
