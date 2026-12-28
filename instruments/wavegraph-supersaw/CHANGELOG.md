# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Compile the seven oscillators, control updates, and output stage from
  `supersaw.wg`. The `pi32v2-simd` feature enables paired mixing on FM-1.
- Use `SupersawVoices<N>` for a custom voice count. `Supersaw` retains
  the original four voices.

## 0.2.0 (2026-12-12)

- Use the ADSR from `wavegraph-envelopes` and the keyboard modes from `wavegraph-polysynth`.

## 0.1.2 (2026-12-08)

### Changed

- Reduce render cost when long amp releases overlap. Unroll the decimator's
  symmetric taps and reuse filter coefficients once the cutoff settles.

## 0.1.1 (2026-12-04)

### Changed

- Skip block mixing when all four amplitude envelopes are idle. Each of the
  28 oscillators advances across the silent span in one step, and filter
  envelopes continue their release.

## 0.1.0 (2026-12-01)
Initial release
