# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Add `ChromeKnob`, a chrome rotary control with a calibrated arc,
  pointer, and engraved scale for raster panels.

- Update the optional `vello_cpu` and `vello_gpu` re-exports to 0.5. Code
  that passes a scene or render context to `VelloPainter` should use the
  re-exported types or the matching 0.5 crates. To resize while retaining
  allocations, replace `reset_and_resize(w, h)` with
  `reset_with(ResetOptions { size: Some((w, h)), shrink: false })`.

## 0.2.0 (2026-12-12)

- Share relative dial motion and addressed pointer gestures across instrument faceplates.
- Add painters for GPUI canvases and Vello software and GPU rendering.
  Re-export the backend crates through their respective drawing features.
- Add `ColorScheme` and `Colorable` so instruments can supply their panel,
  selection and oscilloscope colors to hardware and desktop hosts.
- Share WG-338’s rack lettering, startup artwork, and minimum splash duration
  with desktop instruments. The optional `splash-build` feature bakes each
  instrument’s title and status at build time.

## 0.0.4 (2026-12-08)

- Add a `Layout` trait with `Scaled` faceplates and `Responsive` fixed and
  flexible tracks. Center a logical panel in a drawable with a uniform scale.
- Allocate adjustable split views from preferred sizes, continuous weights,
  and playable minima. Presentations can request a stricter minimum or ask
  the rack to keep a full editor open during a collective fold.

## 0.0.3

- Add reusable LEDs and dials, native vector painting and responsive
  instrument panel layouts for embedded and desktop racks.
- Allocate rows and columns with shared whole-window layout rules.

## 0.0.2 (2026-12-04)

### Added
- Add `TriggeredSweep` for rising-edge oscilloscope capture and
  `waveform_columns` for peak-preserving display downsampling.
- Share the FM-1 panel lettering and model marks, including the Orbitron font
  license, and expose the TB-303 RGB565 palette with the `embedded-graphics` feature.

## 0.0.1 (2026-12-04)
Initial release
