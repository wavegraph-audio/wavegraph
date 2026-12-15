# Changelog

## Unreleased

- Add `CompactGuitar` for four independent picks in under 4 KiB and
  `set_output_gain` for headroom before integer PCM conversion.
- Store 936 bytes of oscillator starting values for the six plucks in
  `compact` builds. Reconstruct each cycle once per pick.
- Add legato slides that take over from the automatic bend at the current
  pitch and retain the original pick and string history.
- Allow smaller voice banks through `GuitarVoices<N>`, add an optional
  `compact` build, and share bend plotting and encoder steps with hosts.
- Add the 9PM and Nylon programs, a four-voice plucked-string
  instrument, an optional catalog entry, and a stereo listening example.
