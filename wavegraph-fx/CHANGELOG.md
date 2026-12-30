# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.1 (2026-12-29)

### Added

- Expose the sample-peak `Limiter` used by `MasterBus` for standalone
  mono and stereo processing.

## 0.3.0 (2026-12-27)

### Added

- Add Spiral as a pitch-bending delay insert and a wet-only return.
  `Message::Spiral` switches the return between Echo and Spiral without
  allocating a second line.

### Changed

- Use single-precision math for FM-1 master, chorus, and pattern filter
  coefficients to save firmware flash.

## 0.2.0 (2026-12-12)

### Added

- Read and restore a beat division by its detent index and a step pattern by
  its sixteen-bit gate mask. WG-338 uses these for its controls and project files.
- Set a delay's repeat interval in audio frames. Clear delay and reverb
  histories when replacing a source while keeping their control settings.

## 0.1.2 (2026-12-08)

### Added

- Add `Scatter`, a beat-synchronized insert that repeats, reorders and reverses
  slices of the previous cycle using caller-owned PCM16 storage.

## 0.1.1 (2026-12-04)

### Fixed

- Keep the extended delay taps' 4- and 16-frame averaging windows aligned
  with the sample clock during silence. Previously, the echo after a silent
  interval could vary with the host's block size.

## 0.1.0 (2026-12-01)
Initial release
