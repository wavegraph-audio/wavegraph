# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/).

## 0.3.0 (2026-12-27)

- Play MIDI files and record the stereo master as 24-bit WAV with the
  `hardware` feature, also enabled by `media`. The player can send MIDI
  to external devices on supported desktop platforms.

- Accept live loop uploads over Remote v2 with `phrases`, including in the
  `ffi` shared library. Keep playing the last committed loop if the client
  disconnects during an upload.
- Launch, replace, cancel, stop, and inspect a live loop per instrument
  through the host's `Control` handle. Schedule changes on a beat or bar
  while the underlying pattern keeps time. Enable `phrases` by default.
- Import a timed `PatternClip`, compose in beats, and use `compile_phrase`
  to validate the part against an instrument before scheduling notes,
  slides, and parameter changes at sample offsets.

## 0.2.0 (2026-12-12)

- Let remote v2 clients wait for an applied parameter change. MIDI and
  other queries keep flowing on the same connection during a wait.
- Serve remote v2 on existing control streams. Preserve scoped aliases,
  instance bindings, and named ports. Publish applied parameter state even
  when running without a graphical editor. Native edits target one instance
  when several instruments share a MIDI channel.
- Wire the 3389 rack by instance ID and save instrument sounds under
  dotted IDs such as `tb303.1`. Existing patches and saved sounds can
  still use `tb303_1` in ID fields. Remote aliases keep their spelling.
- Resolve `strip=` and `mix=` in the voice's own patch. If a nested track
  previously used a top-level strip or mixer, move the three declarations
  into the same scope.
- Set a global shuffle amount and enable it independently for each banked track.
  The selected clips swing while transport, scene launches, and take automation
  stay on the straight clock.
- Register instrument definitions by stable kind. Each bound instrument owns
  its signal ports, note mapping, controls, faceplate, and saved sound.
  Host sessions can embed an external instrument alongside the built-in rack.
- Read a bound effect's validated WGL construction settings with
  `Editor::initial_effect`, including defaults for omitted options.

- Keep headless playback at the selected tempo when one timer wake spans
  several audio blocks, including on Windows.
- Route native 909 sound edits by instrument instance and report the sounding
  values to the editor.

- Add `Editor::record_over_take` to start a new recording while a previous
  take is looping. The audio thread handles both changes in one command.
  Use `Editor::follow_take` to replay a completed take on the audio clock.
- Add `Editor::set_take_loop` for inclusive bar locators or one-shot song playback.
- Share clip playback, rational clocking and scene/take arrangements through
  `wavegraph-sequencer`; support playback feedback for more than four banks.
- Add the optional `media` feature for progressive MP3 decoding and shared in-memory PCM pages.

- Control individual 808 and 909 voice gains with MIDI CCs 20–25.
- Bring both drum kits forward in the 3389 factory rack and ease the master
  compression to preserve the kick attack.

## 0.1.5 (2026-12-08)

### Added

- Load patches containing named WGL subpatches. A 909 inside a subpatch
  receives live notes on its assigned MIDI channel, with separate kit-mix
  and kick outputs.

## 0.1.4

- Add the host editor for live rack controls, named pattern banks and scene
  launches. Follow playback and waveform updates from the audio renderer.
- Edit channel inserts, sends and master effects during playback. Apply the
  909's parallel kick drive to the drum mix and feed the dry kick to the sidechain.

## 0.1.3 (2026-12-05)

### Added

- Embed the desktop engine with `Host::start`, or drive a `Session` on an
  existing Tokio runtime. `Rpc` accepts connected async streams, including
  TCP connections and Unix socketpairs.
- On Unix, the optional `ffi` feature exports a C API for compiling `.wg`
  source, starting hosts from source or a compiled patch, and shutting them
  down. The host duplicates the supplied socket descriptor for remote control.
- The `cli` feature enables the command-line player by default. Library
  consumers can disable it to omit argument parsing and logging setup.

## 0.1.2 (2026-12-05)

Skipped. The packaged host resolved `wavegraph-remote` 0.1.1, which lacked
`protocol::is_shutdown`. Verification failed before the upload to crates.io.
[Failed release job](https://github.com/wavegraph-audio/wavegraph/actions/runs/47577495710/job/145854059479)

## 0.1.1 (2026-12-04)

### Changed

- **[BREAKING]** The `wavegraph` package now ships only the desktop host.
  The 0.1.0 library API (`Process`, `Port`, `Event` and `ProcessContext`)
  is available in `wavegraph-core`. Existing callers can keep their
  `wavegraph::` imports by changing their dependency to
  `wavegraph = { package = "wavegraph-core", version = "0.1" }`.
- The desktop host requires Rust 1.95.

### Added

- Play text patches on macOS, 64-bit Linux and Windows. Running `wavegraph`
  without a filename starts the bundled 3389 rack with two 303s, an 808 and
  a 909.
- Use `--check` to compile and bind a patch or `--headless` to run it at
  playback speed without an audio device.
- Control playback and inspect the running graph with `wr` over a Unix socket.

## 0.1.0 (2026-11-20)
Initial release
