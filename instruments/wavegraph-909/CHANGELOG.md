# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Compile the drum and cymbal signal paths from `tr909.wg` and share
  the PCM playback cursor with `wavegraph-voices`.

## 0.2.0 (2026-12-12)

- Describe native controls and gains, including the linked decay mapping on CC75.

- Edit kick tuning in Hz and the three modeled decays in whole percent.
  Expose native readback and pointer gestures for each instance. MIDI CCs 16
  through 19 edit the four parameters, and CC 75 adjusts all three decays.

- Add per-voice gain for the three modeled drums and three sampled cymbals.
- Use the monosynth's bipolar noise source for the kick, snare and hand clap.

## 0.1.2 (2026-12-08)

- Define receive and transmit key assignments in `tr909.wg`. Expose
  `Voice::midi_note` and `Tr909::note_on`.
- Build the kick body and snare shells from reusable monosynth percussion voices.

## 0.1.1

- Add `BassDrum::parallel_drive` to give the kick more body while keeping
  the dry signal available for sidechain compression.

## 0.1.0 (2026-12-01)
Initial release
