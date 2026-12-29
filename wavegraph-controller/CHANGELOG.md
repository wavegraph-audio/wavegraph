# Changelog

## 0.3.1 (2026-12-29)

- Share panel input decoding and LED feedback across controller
  mappings through `panel` and `Mapping`. Preserve the existing
  `mix_ultra` imports for Mix Ultra clients.

## 0.3.0 (2026-12-27)

- Compile MIDI mappings from TOML. Add experimental support for the
  DJControl Mix, DDJ-200, and DDJ-FLX2 alongside the Mix Ultra.

## 0.2.0 (2026-12-12)

- Decode MIDI controls and drive button and pad LEDs on the DJControl Mix Ultra without allocation.
