# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Enable `live` to launch, replace, stop, cancel, and inspect a loop on one
  instrument in a desktop host. A complete phrase reaches the host before
  it can replace the current loop.

## 0.2.0 (2026-12-12)

### Fixed

- Fit each Wait request into one FM-1 USB MIDI transfer. On a missing
  response, retry with a short Watch within the original timeout.
- Accept a complete FM-1 graph in a burst, including multiple SysEx replies
  in one MIDI callback. Report how many records arrived if discovery times out.
- Retry timed-out FM-1 v2 reads once within the original `wr` timeout.
  Keep edits and playback commands single-shot.
- Show `watch` progress in the terminal REPL even when the value is steady.

### Added

- Share parameter access checks between desktop and FM-1 responders with
  `discovery::validate_parameter`. The `v2::ALL_OPERATIONS` mask includes
  long polling for hosts that support every v2 operation.
- Add bounded long polling with `Client::wait_for_change`. The host can wait
  up to 500 ms for an applied value or owner to change.
- Discover native parameters, MIDI mappings, units, ranges, and choices.
  Read applied values with their owner, edit an individual instrument, and
  follow changes with a pull subscription. Preview linked controls with
  `wr explain tr909.1 cc 75 64`.
- Add allocation-free v2 codecs for firmware. The desktop and FM-1 use the
  same messages over existing MIDI transports.

### Changed

- `wr watch` negotiates long polling by default. Earlier v2 hosts and
  explicit `--interval-ms` requests keep periodic sampling. An unqualified
  REPL watch previews about five seconds. Update older v2 clients before
  using the new Hello operation mask.
- **Breaking**. `Client::graph` and `wr` request remote v2. Use
  `Client::graph_v1` or `wr --v1` for older firmware. Both v1 alias formats
  and ordinary channel-based MIDI remain available.
- **Breaking**. Nodes carry explicit instance and track bindings. Ports have
  optional names. Connections borrow typed endpoints from the graph. Use
  `Display` to print them.

## 0.1.3

- Add sequence-bank transfer messages for exchanging FM-1 patterns and
  scenes over MIDI.

## 0.1.2 (2026-12-05)

### Added

- `Client::request_shutdown` asks a desktop host to shut down over an existing
  connection. The `protocol::shutdown` and `protocol::is_shutdown` helpers
  encode and recognize the request. MIDI Stop still pauses playback.

## 0.1.1 (2026-12-04)

### Added

- Add cursor editing and per-session command history to the `wr` REPL.
- Add `UnixTransport` and `socket_path` for `std` clients on Unix.
- Add `MidiCommand::decode` for MIDI notes, control changes, Start and Stop.

### Changed

- The default build now includes `wr`. On Unix it connects to the local DSP
  host by default. Use `--socket PATH` to select another socket. Enable the
  `fm1` Cargo feature and pass `--fm1` to control an FM-1 over USB MIDI.
- Library users who need `UsbTransport` must now enable `usb` or `fm1`.

## 0.1.0 (2026-12-01)
Initial release
