# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Expose `Polysynth::apply` for hosts that already split audio into spans
  between note and control events.

## 0.2.0 (2026-12-12)

### Added

- Export the four-voice `Keyboard`, `Chord`, and `VoiceMode` types previously
  provided by `wavegraph-core`.
- Use `Keyboard::tuned_voice` to resolve a slot's note and phase increment
  with chord intervals, unison detuning, and Nyquist checks.
- Share playable note checks and mode changes with `Keyboard::press_tuned`
  and `Keyboard::set_mode`. Dispatch ordered events to a mono output with
  `render_mono_events`.

## 0.1.0 (2026-12-03)
Initial release
