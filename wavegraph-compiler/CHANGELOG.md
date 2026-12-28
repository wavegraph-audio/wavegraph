# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Inspect block storage and native port requirements with
  `Schedule::resources` before encoding. Use `build::rack` to check a
  multi-file rack against a board's limits.

- Parse a file once with `Module` and reuse it for MIDI, stereo, named
  signal, and typed control entry points. Bind state slots once for
  signal calls and typed receivers, including through subpatches.
- Derive control variants from a shared schedule with
  `FusionPlan::specialize`. Existing text entry points remain available.
  The v1 bytecode format is unchanged.

- Inspect native state bindings, signal dependencies, and output taps with
  `ir::rack` and `ir::source`. The existing compile functions encode the
  same schedules as v1 bytecode.
- Inspect span setup and per-tick operations with `build::FusionPlan`
  before emitting Rust. Generate typed control routes alongside the
  schedule with `build::messages::scheduled_bindings`.

## 0.2.0 (2026-12-12)

- Add the `build` feature for compiling WGL in Cargo build scripts. Combine
  signal source files, inspect native nodes and output buses, and write the
  compiled bytecode under `OUT_DIR`.
- Generate a kit's MIDI receive and transmit methods from its WGL note patch.
- Allow native nodes to declare `instance=tb303.1` and use `tb303.1.out`
  wherever a cable can use `acid.out`. Import older `instance=tb303_1` values.
- The compiler now reserves the `instance` option for addressing.
  Each component of a catalog port must be a WGL name. Rename numeric
  ports such as `1.out` to `voice1.out` in the catalog and its patches.

## 0.1.1 (2026-12-08)

- Expand named WGL subpatches with scoped instances and public inlets and outlets.
- Compile MIDI note filters and their connections with `compile_note_patch`.

## 0.1.0 (2026-12-04)
Initial release
