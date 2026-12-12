# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Unreleased

### Added

- Share `InstrumentId` between the compiler, sequencer, and hosts.
- Support owned instrument names and publish native parameter descriptors,
  MIDI mappings, and applied state without allocation.

### Changed

- **Breaking:** `wavegraph_core::polyphony` moved to `wavegraph-polysynth`.
  Import `Chord`, `Keyboard` and `VoiceMode` from `wavegraph_polysynth`.
- Move `wavegraph_core::sine_q15` to `wavegraph_monosynth::sine_q15`.

## 0.1.1 (2026-12-08)

### Added

- Add typed stores for components attached to process instances or shared
  resources, including a fixed-capacity table for embedded hosts.

## 0.1.0 (2026-12-01)
Initial release
