# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Compile the pitch, feedback, modulation, and output paths from `fm.wg`.
  Use the shared sine operators and voice allocator from `wavegraph-voices`.

## 0.2.0 (2026-12-12)

- Use the shared keyboard modes from `wavegraph-polysynth` and the Q15 sine lookup from `wavegraph-monosynth`.

## 0.1.1 (2026-12-03)

### Changed

- Use `wavegraph_polysynth::VoiceBank` to assign the four FM voices in poly
  mode. The carrier envelope determines when a released voice becomes idle.

## 0.1.0 (2026-12-01)
Initial release
