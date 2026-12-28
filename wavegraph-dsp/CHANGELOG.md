# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Demonstrate retirement, event recovery, and reconnection with two
  one-shot voices in the `live_edit` example.

- Preserve headroom across bytecode gain and mix operations. Existing
  graphs can sound different when an intermediate signal exceeds full
  scale. Direct `Software::gain` and `Software::mix` calls still saturate.
- Apply standalone Q23 gains up to unity without a redundant output clip.
  Higher gains clip after the signed shift. Standalone PCM mixing computes
  the exact 25-bit sum before clipping.

- Re-export the interpreter and optional async edit queue from
  `wavegraph-vm`. Load and replace a program together with its output
  taps. Existing `Program::decode` callers keep their own tap selection.

- Use `wavegraph_core::sample` for PCM types and conversions. Tests and
  examples bind a `SubtractiveVoice` from `wavegraph-voices` through
  `Process`. The interpreter has no concrete instrument dependencies.

## 0.2.0 (2026-12-12)

- Build the interpreter and DSP kernels against WaveGraph 0.2. Import the process traits and bytecode from `wavegraph_core` 0.2.

## 0.1.1 (2026-12-05)

### Added

- `Patch::render_slices` renders a runtime-selected number of frames into
  caller-owned mono buffers. A host can reuse one bound patch across different
  audio callback sizes.
- The optional `ffi` feature exposes the bytecode interpreter through
  `wavegraph_dsp.h`. C callers supply program storage, processor callbacks and
  planar `f32` buffers. The interpreter requires no heap allocation.

## 0.1.0 (2026-12-01)
Initial release

## `wavegraph` 0.1.0 (2026-11-20)
Initial release under the `wavegraph` crate name.
