# Changelog

## 0.3.0 (2026-12-27)

- Compile the four strings, band gains, and velocity mix from `guitar.wg`.
  Share fractional string playback through `wavegraph-delay`.
- Interpolate steady-note pitch and gain on full-length strings in
  `compact` builds. Keep slides and programmed bends at audio rate.
- Display all three patch names in uppercase (9PM, NYLON, and HOOKY).
- Add HOOKY for fretless slides and independently ringing strings. Native
  tone values 0 and 1 still select Glass and Nylon, and 2 selects Bass.
  CC74 now selects Glass at 0-42, Nylon at 43-84, and Bass at 85-127.
- Add `CompactGuitar` for four independent picks in under 4 KiB and
  `set_output_gain` for headroom before integer PCM conversion.
- Precompute the short plucks and interpolate steady-note controls to
  reduce the cost of playing and sustaining chords. In `compact` builds
  store the short cycles as signed 16-bit samples and reconstruct only
  the long cycles from 1,092 bytes of oscillator starting values.
- Add legato slides that take over from the automatic bend at the current
  pitch and retain the original pick and string history.
- Allow smaller voice banks through `GuitarVoices<N>`, add an optional
  `compact` build, and share bend plotting and encoder steps with hosts.
- Add the 9PM and NYLON programs, a four-voice plucked-string
  instrument, an optional catalog entry, and a stereo listening example.
