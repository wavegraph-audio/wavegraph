# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Add the optional `compact` factory bank encoder and random-access WTD1
  playback. Preserve the original packed 12-bit bank API and samples.
- Add House Organ and Analog Organ to the factory programs. Keep the two
  original WaveEdit banks in their existing order for low-level callers.
- Start both organs two octaves below the key. Preserve soft strikes and
  give a full strike the gain of a linear velocity of 64.
- Share scan controls between MIDI, the FM-1, and the optional rack catalog.
  The rack defaults to one-key minor sevenths on House Organ.

## 0.2.0 (2026-12-12)

- Use the ADSR from `wavegraph-envelopes` and the keyboard modes from `wavegraph-polysynth`.

## 0.1.1 (2026-12-04)

### Changed

- Use `wavegraph_polysynth::VoiceBank` to assign the four wavetable voices
  in poly mode. Each voice's amplitude envelope determines when it is idle.
- Precompute the phase shift and wrap mask for each wavetable level so
  sample interpolation needs fewer operations in the render loop.

## 0.1.0 (2026-12-01)
Initial release
