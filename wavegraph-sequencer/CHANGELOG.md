# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

### Added

- Rotate a range of steps within a bar with `block::Span`.

- Share live launch boundaries and revision readback with `When` and `LoopStatus`.
- Compose, transform, and compile beat-based phrases with the optional
  `alloc` feature. Import timed MIDI clips, shape native parameter ramps,
  and schedule the resulting events without allocating during playback.
- Add exact `Beat` positions and `BeatDuration` spans in quarter notes.
- Schedule borrowed `Timed` events at sample offsets with `Scheduler`. Preserve
  same-frame order and fractional timing across blocks and tempo changes.

## 0.2.0 (2026-12-12)

### Changed

- `track::InstrumentId` now re-exports the shared type from `wavegraph-core`.
  Parsing and display use `tb303.1`. Use `parse_saved` to import `tb303_1`.

### Added
- Add sample-accurate sixteenth-note shuffle against the rational transport clock.
- Shared allocation-free clip playback and note ownership for desktop and FM-1.
- Native-width rational audio clock and generation-based transport snapshots.
- Quantized scene launches, take recording and arrangement playback.
- Inclusive loop locators for arrangement replay and clip cursor positioning.
