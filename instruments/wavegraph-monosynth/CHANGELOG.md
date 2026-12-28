# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Share the waveform selector, filter cutoff steps, and ADSR fader ranges
  between FM-1 and VIBEFM in the `controls` module.

## 0.2.0 (2026-12-12)

- Retune a ringing percussion `SweptTone` while preserving its phase and envelopes.

- Expose `sine_q15`, the interpolated oscillator waveform shared with the FM
  synth and organ.

- Expose the two-pole percussion band-pass used by the 808 and 909.

- Add `percussion::DampedResonator` for pulse-excited tones and
  `percussion::LfsrNoise` for seeded bipolar noise.

## 0.1.2 (2026-12-08)

- Add `percussion::SweptTone`, a phase-reset one-shot process with independent
  pitch and amplitude decays, and its `RoundedTriangle` oscillator.

## 0.1.1 (2026-12-03)

### Added

- Add filter envelope messages for ADSR, source and depth.
- Add oscillator shape control for sine, triangle, sawtooth and square.
- Add `Monosynth::render_if_active` for mixers that skip suspended voices.
- Expose `FourPoleLowPass` so other instruments can reuse the four filter stages.

### Changed

- **[BREAKING]** Mark `Message` as `#[non_exhaustive]`. Add a wildcard arm to
  downstream matches that previously listed every variant.

## 0.1.0 (2026-12-01)
Initial release
