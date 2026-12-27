# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

### Added

- Describe internal signal arithmetic with `Dsp::bus_format`. Existing
  implementations default to their own block kernels.

- Add `Process::try_reset` for hosts retiring a processor between blocks.
  The default reports unsupported and preserves state.

- Add `I24::attenuate` for faders between silence and unity. It rounds
  toward negative infinity, matching the bytecode gain operation.
- Add `I24::interpolate_pcm16` for bounded interpolation between two
  PCM16 samples in Q23 units.

- Share the v1 signal program's storage requirements between compilers
  and interpreters with `bytecode::Resources`.

- Import `I24`, `Sample`, `FromSample`, and `pcm16_from_f32` from
  `wavegraph_core::sample`. Remove the separate `wavegraph-sample` dependency
  and migrate all users of `I24` together so they share one type.

### Changed

- `I24::new_unchecked` now clips out-of-range words instead of storing them
  verbatim. This prevents overloads from changing sign when narrowed to
  `i16`. In-range words are unchanged. Both `I24::new_unchecked` and
  `I24::from_pcm_i32` can be used in constants.

## 0.2.0 (2026-12-12)

### Added

- Identify instrument instances with `InstrumentId`. Parse dotted IDs such as
  `tb303.1` and accept legacy IDs when loading a saved project.
- Browse and recall instrument presets with `Preset` and `PresetBank`.
- Address parameters with `ParameterRef`, describe their MIDI mappings, and
  track manual edits and automation without allocation.
- Implement `Clone` for `Tuning`.

### Removed

- **Breaking**. Import `Chord`, `Keyboard`, and `VoiceMode` from
  `wavegraph_polysynth` 0.2 instead of `wavegraph_core::polyphony`.
- **Breaking**. Import `sine_q15` from `wavegraph_monosynth` 0.2 instead of
  `wavegraph_core`.

## 0.1.1 (2026-12-08)

### Added

- Add typed stores for components attached to process instances or shared
  resources, including a fixed-capacity table for embedded hosts.

## 0.1.0 (2026-12-01)
Initial release
