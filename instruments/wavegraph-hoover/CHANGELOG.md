# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Add `HooverVoices<N>` for hosts with larger polyphonic banks. The
  `Hoover` alias keeps the FM-1's four voices and original levels.
- Share the four-knob performance controls, envelope editor, and contour
  display units between the FM-1 and VIBEFM panels.

## 0.2.0 (2026-12-12)

- Use the MKS-50 envelope timing from `wavegraph-envelopes` and the keyboard modes from `wavegraph-polysynth`.

## 0.1.1 (2026-12-04)

### Changed

- Use `wavegraph_polysynth::VoiceBank` to assign Hoover's four voices in
  poly mode. Each voice's Alpha Juno-style envelope reports whether it is
  held, released, or idle.
- Use the shared `FourPoleLowPass` for the four low-pass filter stages.
  Hoover supplies the cutoff coefficient and resonance feedback.

## 0.1.0 (2026-12-01)
Initial release
