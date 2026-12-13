# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/).

## 0.2.0 (2026-12-12)

- Include the Ubuntu and Orbitron font notices in the desktop archives and
  print them from a standalone executable with `--font-licenses`.

- Add a global Shuffle amount and an independent switch on each instrument.
  Save the groove in a project and hear it in both live playback and WAV export.
- Offer Save, Discard, or Cancel before closing an edited project or opening
  another one. Save waits for the audio engine and the completed file write.
- Read the 808's four dials and both kits' voice levels from the audio engine.
  External edits appear on the rack and survive saving and reopening a project.
- Initialize rack controls from the settings used by the audio engine. The
  reverb, delay, and master controls follow a uniquely identifiable processor
  when a patch renames it.

- Record individual pattern launches and full-resolution 303 control values
  on the song clock. Click a song bar to correct a single instrument launch.
  Project files and WAV export include these performances. Earlier project
  files reopen with empty automation lanes.

- Save and reopen self-contained WG-338 projects, and export the inclusive
  transport locators to a stereo 24-bit WAV using the live rack's DSP.

- Store a scene with the STORE key. Duplicate any instrument pattern into
  another slot, including its timed MIDI and loop length, and undo the copy.

- Print TB-303 above Bass Line in the FM-1's Orbitron Bold lettering on both
  expanded and folded 303 faceplates.
- Give the 909 four sound controls for kick tune, kick decay, snare decay,
  and clap decay. A drag follows its original instrument through track selection,
  and fine tuning reaches between MIDI steps. Center the drum knob labels on
  both faceplates.

- Join Play and Record in a single illuminated transport. A Pattern/Song
  rocker opens the song sequence from the rack. Set inclusive Start and End
  bar locators and enable Loop to repeat a phrase. Song plays through once by default.
- Center scene keys, lane keys, and song bars on the same row.
- Place the drum ruler's rhythm and level headings directly above their
  controls and remove the recorder instructions from the faceplate.
- Place scenes above the step inspector, show FM-1 sync when the device
  connects, and align the master scope with the stereo meters. Anchor the
  pattern lengths, bar selectors, and FX buttons to their panel edges.
- Select patterns from larger, adjoining numbered keys in each instrument's
  colors. Hold Alt or Option to launch all four instruments from the keyboard.
- Keep the master bus, per-track mixer strips, and track effects on one screen.
  Move step, scene, sync, and take controls into the transport area. Each faceplate
  and its effects shelf can be folded independently. Track shelves start folded,
  and the channel fader and meter sit above its two send knobs. The pattern
  bank and mixer fill their instrument's row, with matching narrow gaps.
- Put bar navigation in each 303's step editor. Add editable red LED displays
  for tempo and the 1 to 64 step loop inside each pattern bank.
  Shortening a loop preserves its later notes and slides.
- Record and loop scene-launch takes with the same `wavegraph-sequencer`
  arrangement engine used by the FM-1.
- Keep unchanged instrument faceplates, control positions, and transport
  readouts on the GPU across rack edits and playback frames.
- Scale cached instrument faceplates on the GPU during window and divider
  drags, then redraw at the final display resolution.
- Use `wavegraph-patterns` for the four rack banks in workspace and packaged builds.
- Add a level fader beside each 808 and 909 drum lane.
- Bring the 909 kick and 808 percussion forward in the factory mix and give
  the kick more headroom at the master.
- Antialias the master and instrument scope traces on the GPU so steep
  transitions retain their line width.

## 0.1.2 (2026-12-08)

### Changed

- Draw the WaveGraph splash at 1× or 2× and redraw it when the window
  changes size or moves between displays with different scale factors.
- Publish the crates.io package and the attested desktop downloads independently.

## 0.1.1 (2026-12-08)

### Changed

- Keep the splash visible for at least one second while the rack loads.
- Zoom the rack proportionally and switch all four instruments to
  performance strips together in small windows.
- Drag the grips between open instruments to adjust their relative heights.
  Drag beyond a playable minimum to fold a single instrument.
- Fill the window around the scaled instruments. The master waveform uses
  extra height, and wide windows give monitoring and mixer faders more room.
- Open Master FX by default when the rack starts.
- Use each drum machine's MIDI key map when exchanging pattern edits with
  the FM-1.

## 0.1.0 (2026-12-06)
Initial release
