# Changelog

## 0.3.0 (2026-12-27)

- Add `Clip::to_phrase` behind the optional `phrases` feature for composing
  variations of factory clips.
- Accept saved Guitar edits at bank ID 12 and expose `Event::new` for
  host-defined clips. Existing bank IDs and factory fingerprints stay fixed.

## 0.2.0 (2026-12-12)

- Move saved-pattern addresses and songs to `bank` and add the packed and sparse
  bar codec used by both hosts. The `factory` module exposes the complete image
  and fingerprints. Existing banks retain their byte format.
- Rename the `wg338`, `fm1`, and `fm1-sync` feature selections to `acid-rack`,
  `all-banks`, and `bank-sync`. Enable both `all-banks` and `bank-sync` for the
  complete playback catalog and synchronization metadata.
- Expand all ten banks to sixteen slots. Slots 9–16 pair unused AfterBirth
  parts with original WaveGraph arrangements.
- Extract the ten factory MIDI banks, WGS1 compiler, and zero-copy clip reader
  used by WaveGraph FM-1 and WG-338.
