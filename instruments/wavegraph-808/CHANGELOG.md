# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Compile the drum signal paths and note routing from `tr808.wg` and
  use the shared percussion voices in `wavegraph-voices`.

## 0.2.0 (2026-12-12)

- Publish the four timbre controls and six stem gains with their MIDI mappings.

- Raise the cowbell output by 3.5 dB and add per-voice gain with unity at 64.
- Compile the kit's receive and transmit note assignments from `tr808.wg`.
- Add a handclap on MIDI 39 and a cowbell on MIDI 56. The kit now exposes
  seven signal outlets and `next_voices` returns six samples in dry-stem order.
  The new stems follow the open hat.
- Build the kick body and snare shells from the monosynth's damped resonator
  and use its bipolar noise source for the snare wires.

## 0.1.1 (2026-12-08)

- Expose `Voice::midi_note` for sequencers and external MIDI output.

## 0.1.0 (2026-12-01)
Initial release
