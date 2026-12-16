# Changelog

## 0.2.0 (2026-12-15)

- Add a four-voice plucked-string instrument with 9PM, Nylon, and HOOKY
  programs, an optional catalog entry, and a stereo listening example.
- Play fretless bass with HOOKY. Slide between pitches without picking
  again, or let individual strings ring independently. A slide takes over
  from the automatic bend at the current pitch.
- Select Glass, Nylon, or Bass with native tone values 0, 1, or 2.
  CC74 selects Glass at 0-42, Nylon at 43-84, and Bass at 85-127.
- Allow smaller voice banks through `GuitarVoices<N>` and share bend
  plotting and encoder steps with hosts.
- Add `CompactGuitar` for four independent picks in under 4 KiB and
  `set_output_gain` for headroom before integer PCM conversion.
- Precompute the short plucks and interpolate steady-note controls to
  reduce the cost of playing and sustaining chords. In `compact` builds,
  store the short cycles as signed 16-bit samples and reconstruct only
  the long cycles from 1,092 bytes of oscillator starting values.
