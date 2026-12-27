# Changelog

## 0.3.0 (2026-12-27)

- Preserve intermediate sums and amplified signals in the standard
  floating-point and Q23 backends. Clip at host taps and PCM ports.
  The v1 wire format and caller-owned buffer sizes stay the same.

- Extract the bounded v1 interpreter and async edit queue from
  `wavegraph-dsp`. The original import paths remain available.
- Inspect a program with `verify`, load it with ordered output taps,
  and switch the taps and instructions together between blocks.
- Add `Patch::route_events` to return inactive batches to the host and
  `Patch::replace_with` to handle newly disconnected processors once.
  Plain `render` still rejects stale events, and `replace` still parks
  disconnected processors with their state intact.
