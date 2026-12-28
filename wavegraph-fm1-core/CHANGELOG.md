# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

### Added

- Start CPU1 after Bluetooth calibration with `Runtime::boot_with_timers`.
  The running board clock continues through the handshake.
- Start the DSP worker and acquire the board with `Runtime::boot`. Use
  `Startup::start_blocking` for a fixed graph or `Startup::prime` for an
  editable graph with separate DAC startup.
- Run the tone example on a host and follow the rustdoc tutorials from
  the first note to a standalone app with panel controls. Hosted rustdoc
  now includes the firmware API.

### Changed

- Use FM-1 0.3 for CPU1 startup, audio, and RTICX.
  The build helper uses the BSP's linker wrapper and target checks.
- Allow each application to size its CPU0 stacks at link time. The tone
  example keeps the existing 16 KiB user and 20 KiB supervisor stacks.

## 0.2.0 (2026-12-12)

### Changed

- Use the FM-1 BSP for CPU1 startup, fault parking, and stack watermarks.
  WaveGraph still clears its mailbox and reserves the worker stack at link time.
- Re-export `fm1_audio::OutputHealth` at the existing path.

## 0.1.2 (2026-12-08)

### Added

- Accept additional target compiler flags through `WAVEGRAPH_TARGET_RUSTFLAGS`
  in the firmware build script.

## 0.1.1 (2026-12-04)

### Added

- Add `Driver::refill_with_ready_wait` so CPU0 can give CPU1 time to finish
  the current audio block after the DMA interrupt arrives. The caller chooses
  a budget in TIMER4 ticks, capped at a quarter of one DMA half-period.
- Document how to build the `tone` example, follow a block through both cores
  and use the example as the starting point for a standalone FM-1 firmware.

### Changed

- Raise the minimum supported Rust version from 1.88 to 1.95.

### Fixed

- Use the `fm1` 0.2.4 BSP to install and check CPU1's stacks before its first
  Rust callback. CPU1 now signals readiness and enters the renderer on the
  same 12 KiB user stack.

## 0.1.0 (2026-12-01)
Initial release
