# Changelog

## 0.3.0 (2026-12-27)

- Use `wavegraph_core::sample::I24` in place of `wavegraph_sample::I24`.

## 0.2.0 (2026-12-12)

- Add the required `InstrumentDefinition::descriptors` field for discovery.
  Read the applied base, effective value, and owner through `Snapshot::state`.

- Add instrument definitions, per-instance processors, sound snapshots, and
  playable faceplates for statically linked WaveGraph instruments.
