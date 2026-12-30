# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Unreleased

- Hold FX on an instrument scope to open the visualizer. Tap EDIT and
  turn ALGORITHM for Feedback, Plasma, Tunnel, or Terrain. Hold FX to
  cycle three variations of each. Tap FX or HOME to return to the
  selected control. A separate FX tap opens Beat FX.
- During visuals, the white keys choose patterns and PRESETS briefly
  shows the channel number. EDIT assigns K1–K4 to motion, trails,
  size, and color. Hold GLO to mix with white keys 1–4 as mute buttons
  and 5–16 available to play.
- Tap FX to open Beat FX. Use the lit OCT button or EDIT to switch between
  Insert FX and Beat FX. Tap FX to close either bank, even with an insert
  selected.
- In the stopped pattern bank and in STEP, use the lit OCT buttons to
  page through bars without changing pitch.
- Turn K4 in the pattern bank to loop the first 1 to 64 steps, up to the
  original length of the pattern. Restore the full loop to hear the rest.
  Lengths last until power-off. SAVE keeps edits across the full pattern.
- On Beat FX Echo, turn ALGORITHM right for Spiral and left for Echo.
  Change the beat division to bend Spiral's pitch while a repeat rings.
  Both modes share the send steps, input gate, and delay memory.
- Keep the four breaks, RAVE RISE, OH HO, and the clipboard in the standard
  sampler. Install the [extended bank](INSTALL.md#extended-sample-bank) with
  M-Flasher to add MIN7 STAB, AIRHORN, LASER ZAP, RAVE STAB, and OOH.
  Moving those recordings frees 14 sectors (56 KiB) for the Hub build.
- Play the 909 closed hat directly from flash to reduce the cost of each
  offbeat. The open hat and ride retain lossless compression.
- Give SAMPLE and TAPE LOOP an 88 KiB shared PCM16 buffer. At 120 and
  122 BPM, one bar records at 22.1 kHz and two bars at 11 kHz.
- Play the four rack channels from TRS MIDI alongside USB and the panel.
  Handle notes, CCs, and Guitar pitch bend. Keep other sources' held and
  latched notes through a USB disconnect or a TRS receive overrun.
- Reserve 40 KiB for CPU0 startup and 24 KiB for interrupts. Decoding
  the factory graph exceeded the old 16 KiB user stack in the emulator.
- Move to the FM-1 0.3 prerelease. Give the deadline clock its own TIMER2
  alarm, and borrow the existing signed Q23 sample planes for both DAC
  playback and USB capture. Use the BSP linker and machine checks with
  pi32v2 Rust 1.101.0-1 and LLVM 23.1.8-6.
- Set the cursor advance in melodic STEP. On the 303, copy a phrase,
  transpose it with the keys, rotate it, and undo the whole pass.
- Recover nine more 4 KiB sectors in both firmware builds. Store the 909
  cymbals as lossless WGR1 streams, read WTD1 wavetable cycles directly
  from flash, share panel guide captions, and use single-precision filter
  coefficients. Keep the two SEQ copies at their existing addresses.
- Give each 303 dial to the player until one second after its last turn.
  The pattern then resumes at its current value.
- Hold EDIT and turn PRESETS to replace an instrument. A moving green
  outline marks the channel. Release EDIT to keep the selection.
- Tap SEL on the instrument screen to mute its pattern and keep the keys
  live. Hold SEL to solo as before. Use HOME + SEL for the scope source.
- Keep HOME lit when switching between Beat FX and Insert FX. With an
  insert selected, HOME returns to sends before leaving the bank.
- Fold the standalone organ into Wavetable. Assigning Wavetable now plays
  House Organ in minor sevenths two octaves down. ALGORITHM also selects
  Analog Organ, Resonant Saw, and Vocal Formants. Both organs preserve
  light touches and leave about 6 dB more headroom on hard strikes.
- Keep the house root phrases and the voiced Wavetable patterns in their
  existing, separate sequence slots. Select WAVETABLE as the sidechain key
  for any of these programs.
- Reduce the DSP cost of sustained Guitar leads during playback. Keep
  the full-length Slide strings and label the patches 9PM, NYLON, and HOOKY.
- Start Guitar with reverb only. Keep its send edits separate on each
  channel and restore the regular sends when switching away.
- Tap EDIT on Guitar to choose Slide or four-voice Poly. Start 9PM in
  Slide and NYLON in Poly. Record and edit chords in the same bank.
- Add HOOKY, a fretless bass program for Guitar. Start in Slide with the panel
  two octaves lower, or select Poly to let held strings ring independently.
- Slide between overlapping keys and record the return to an earlier
  held key on both Guitar and the TB-303.
- Add Guitar to all four channel pickers with the 9PM and
  NYLON programs, a bend editor, live USB MIDI wheel control, and a
  four-bar lead in slot 1. Keep the starting rack and saved bank IDs.

## 0.2.0 (2026-12-12)

- Put Overdrive before Attack on the 303. One clockwise click of SELECT
  from idle puts Overdrive on ALGORITHM in both the scope and ENV views.
- Use the same `wavegraph-sample` 0.2 planes for graph output and
  `fm1-audio` 0.2.3 stereo playback and USB capture.
- Let a remote watch wait up to 500 ms for an applied parameter change.
  Continue processing ordinary MIDI while the request is pending.
- Use the BSP for panel gestures, piano keys, dirty text cells, USB MIDI
  framing, stereo capture, and audio timing. Keep the 303's coarse and fine
  knob response and the selected ALGORITHM control independent.
- Retain the first USB copy fault and its value across a warm reset using
  the BSP's fault report.
- Let a batched 32-click turn reach full tape level from zero, just like
  32 individual turns.
- Publish the applied rack over remote v2. Inspect and edit the 303, 808,
  909, and organ in native units. Read back changes after audio submission.
  Route incoming CCs to the advertised kit and organ controls. Keep the
  two v1 graph queries available for older clients.
- Pack factory patterns losslessly in flash and unpack them at boot. Keep
  the existing edit bank format, capacity, and factory fingerprint.
- Sweep Cutoff, Resonance, Env Mod, and Decay in 20 clicks each on the 303
  scope. Keep fine adjustments in ENV and on ALGORITHM.
- Start a blank bar or duplicate the displayed bar in SEQ. Return to the source while playing, or undo the latest variation while stopped.
- Program an 808 or 909 row with the sixteen white keys. The lowest six black keys select the drum, and SELECT switches to pad entry at the cursor.
- Hold SEL on an instrument or in the mixer to solo the focused channel. Tap SEL to restore the mix.
- Use `wavegraph-sequencer` for clip playback, timing and JAM arrangements,
  preserving the compact saved bank format and frame-timed instrument routing.
- Start the M1 Organ in one-key minor seventh chord mode, one octave lower, with house patterns and an on-panel playing guide.
- Compile the factory SEQ bank from the shared MIDI sources in `wavegraph-patterns`.
- Mix individual 808 and 909 voices on the ENV page.
- Bring both drum kits forward in the factory mix and ease the master compression.
- Keep generator previews in slots 15 and 16 separate so a queued pattern
  starts on the next downbeat.
- Record held notes across sixteenths, slide between overlapping 303 notes,
  and remove a single pitch from an edited chord with SEL and the key.

## 0.1.8 (2026-12-08)

### Fixed

- Fix a panic in the first audio interrupt that left the FM-1 emulator
  buzzing during boot and unresponsive to PLAY.

## 0.1.7 (2026-12-08)

### Added

- Launch four-strip scenes on bar boundaries from the JAM page. Record and
  edit takes of up to 32 bars, and sync pattern banks, scenes and takes with
  WG-338 over USB MIDI.

### Changed

- Give the 909 kick more body with parallel drive. The dry kick still drives
  the bass channels' sidechain compressors.

## 0.1.6 (2026-12-05)

### Changed

- Use `wavegraph-ui` 0.0.2 for panel lettering and instrument logos.
  The TB-303 faceplate and oscilloscope share their color palette with VibeFM.

### Fixed

- Reduce DSP load during playback when long Super Saw amp releases overlap
  and keep all four voices active.

## 0.1.5 (2026-12-04)

### Changed

- Draw the 303's dials with `wavegraph-ui` 0.0.1. The mixer knobs share
  the same 17-position pointer sweep.

### Fixed

- Restore the large white-on-black channel number when turning PRESETS in
  editors such as SEQ, ENV, LFO and ARP. The number stays visible for
  750 ms after the last detent.

## 0.1.4 (2026-12-04)

### Added

- Assign the four-voice, SH-01A-inspired Polysynth to any channel. Its SEQ
  bank starts with the organ's eight chord patterns and saves edits separately.
- On Monosynth and Polysynth, adjust oscillator shape and filter envelope
  depth from the instrument screen. Route the LFO to Shape for pulse-width
  modulation on the square wave. On the ENV page, choose the amp ADSR or a
  separate filter ADSR to sweep each voice's filter.

### Changed

- Compile the factory rack from `assets/rack/graph.wg` at build time. DAC
  playback, USB capture and `wr --fm1 graph` use the same output bus bindings.
- Reduce DSP work between notes by skipping idle Polysynth voices and
  advancing all 28 Super Saw oscillators together when its four voices are silent.
- To control the FM-1 with `wr`, install `wavegraph-remote` with the `fm1`
  feature and run `wr --fm1`.
- After release verification, wavegraph.org deploys the emulator image from
  the latest stable FM-1 release.

### Fixed

- Let the `fm1` 0.2.4 BSP install and check CPU1's 12 KiB renderer stack
  before its first Rust callback.
- Keep extended echo taps aligned to the sample clock through silence, so
  the next note's echo timing is independent of render block size.

## 0.1.3 (2026-12-02)

### Fixed

- Reduce audio dropouts when switching a TB-303 to Pump Panel during
  playback, especially while recording over USB. The FM-1 now gives the
  DSP up to 725 µs from refill entry to finish a block and starts the next
  render before copying the remaining stereo frames to USB.

## 0.1.2 (2026-12-02)

### Fixed

- Verify release attestations using the annotated `fm1-build` v1 tag's
  object ID so the emulator deployment can proceed after verification.

## 0.1.1 (2026-12-01)

### Added

- Bundle the Firmware Hub updater in the `.fwsc` package. USB-enabled FM-1
  units can start an update directly from running WaveGraph firmware.
- Publish build attestations for the `.fwsc` package and the emulator
  `.bin`. Verify both against the release tag, source commit and builder
  before deploying the emulator image.

### Changed

- Update to `wavegraph-303` 0.1.2. The TB-303 shares its Q23 render loop
  to save 1,460 bytes of executable SRAM and skips redundant work in the
  filter and overdrive paths.
- Raise the minimum supported Rust version for `wavegraph-fm1` to 1.95.

## 0.1.0 (2026-12-01)
Initial release
