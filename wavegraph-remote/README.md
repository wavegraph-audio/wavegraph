# wavegraph-remote

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A Rust client for MIDI control and live graph discovery. It includes the
`wr` command by default. The same client operates a local [`wavegraph` host][host]
over a Unix socket or an FM-1 over USB MIDI.

Play a MIDI channel, trace the running graph, and inspect or edit an individual
instrument in its native units. Install the [WaveGraph firmware][firmware] on
an FM-1 for graph discovery and Start/Stop. Earlier MIDI firmware can still
receive ordinary notes and control changes.

## Two 303s, one MIDI channel

Suppose two 303s play a bass line in unison. Send CC74 on their shared
channel and both filters sweep. How can a controller open just the second
filter, then follow it when the sequencer takes over?

Remote v2 borrows its approach to discovery from [OSCQuery][oscquery]. A control
surface can ask the running rack which controls exist, how to label them,
and what values they accept. It can draw a cutoff dial in Hz without
knowing anything about a 303 in advance.

OSCQuery describes an Open Sound Control (OSC) address space in JSON over
HTTP. WaveGraph describes a signal graph and its controls over MIDI SysEx.
An OSCQuery client would need a bridge to speak to a WaveGraph host.

You can try the same edits on the stock 3389 rack. Its two 303s use
separate channels, but the instance names work either way.

```sh
wr controls tb303.2
wr explain tb303.2 cc 74 64
wr set tb303.2 cutoff 721
wr watch tb303.2 cutoff
```

`controls` lists the second 303's parameters. `explain` shows that CC74 at
64 maps to 721 Hz without sending a CC. `set` queues that frequency for
one instance. `watch` reads back what the engine applied. Reading a value
is safe during automation. Sending it back as a CC could take control
away from a playing clip.

## Features

The `usb` and `fm1` features use `fm1-usb` 0.3 and require Rust 1.95.
The protocol and local CLI still support Rust 1.88.

| Features | Contents |
| --- | --- |
| `cli` (default) | `wr` and the host client, with local socket support on Unix |
| `fm1` | Adds `wr --fm1` and the `fm1-usb` MIDI transport |
| `std` | Transport-independent host client and `UnixTransport` on Unix |
| `live` | Adds `std`, a phrase builder, and Remote v2 live loop transactions |
| `usb` | Adds `UsbTransport` to the host library |
| `socket-cli` | Alias for `cli` |
| No features | Bounded, allocation-free `no_std` protocol types and codecs for firmware |

Terminal I/O, REPL state and note audition timing live under `src/bin/`.

## CLI

On Unix, start the local [DSP host][host]. In a second terminal, install
`wr` from crates.io and run it.

```sh
cargo install --locked wavegraph-remote
wr hello
wr graph
wr play
wr stop
wr --channel 3 note 36 100 250
wr
```

Both processes use `$XDG_RUNTIME_DIR/wavegraph.sock` when the runtime directory
is absolute, otherwise `~/.wavegraph.sock`. Pass `--socket PATH` to both to
select a different socket.

To control an FM-1, build with the `fm1` feature and pass `--fm1`. On
Debian/Ubuntu, install `pkg-config` and `libasound2-dev` before building
this feature. macOS uses CoreMIDI.

```sh
cargo install --locked --features fm1 wavegraph-remote
wr --fm1 graph
wr --fm1 --port "WaveGraph FM-1"
```

`--fm1` discovers an attached device. Add `--port` to select a MIDI port by
name or an unambiguous substring. With either transport, `--timeout 2` sets
the timeout in seconds for each request. `wr --help` and `wr help` work offline.

For FM-1 v2 reads, `wr` reserves half the timeout for one retry. If a read
times out, it discards any partial result and starts a fresh request with a
new ID. A final graph timeout reports the number of matching records on
the last attempt. Edits and musical MIDI messages are sent only once.
MIDI Start and Stop have no receipt. Sending Start twice restarts the FM-1
sequence.

Discovery defaults to remote v2. For a v1 endpoint, use `wr --v1 graph` or
`wr --fm1 --v1`. Legacy snapshots expose aliases and numbered ports.
Native parameter commands require v2.

The local socket carries one complete MIDI message per frame. A one-byte length
prefix counts the following 1 through 112 bytes. Notes, controllers, transport
commands and graph discovery use the same MIDI bytes as the USB endpoint.

With no command, `wr` opens a REPL. Use Up and Down to recall commands from
the current terminal session, and Left and Right to edit before pressing Enter.
Try the desktop host's `3389.wg` rack with these commands.

```text
wr[ch1]> nodes
wr[ch1]> inspect tb303.1
wr[ch1]> set tb303.1 cutoff 315.125
wr[ch1]> get tb303.1 cutoff
wr[ch1]> watch tb303.1 cutoff --count 20
wr[ch1]> explain tr909.1 cc 75 64
wr[ch1]> select tr909.1
Selected drums909 on channel 4. Selection follows the channel if its instrument changes.
wr[ch4]> note 36 100 250
wr[ch4]> quit
```

`TARGET` accepts an instrument ID such as `tb303.1` or an exact alias such as
`acid`. A missing ID never resolves to an alias. `set` requires an ID. It edits
just that instance, even if another 303 listens on the same channel. A queued
edit can still be pending when you query the applied value. `explain` previews
every parameter mapped to the controller on that target. For example, CC75
on the desktop 909 sets the kick, snare, and clap decays together.

`watch` prints a snapshot, then asks the host to wait for a change to the
base value, effective value, or owner. A turn of the knob can wake the
request on the next observed audio block. After 500 ms of quiet the host
normally replies `Unchanged`. The client renews the request after either
reply. Use `--interval-ms N` for periodic sampling instead. On earlier v2
hosts, `wr` automatically samples every 50 ms. If an FM-1 Wait times out,
`wr` spends its one retry on a short Watch of the same parameter. A valid
reply resumes monitoring at 50 ms intervals for the rest of that command.
The fallback is reported on stderr. A new command tries long polling again.

In the REPL, `watch tb303.1 decay` previews about five seconds of changes.
An explicit interval keeps the previous REPL default of 100 samples.
From the shell, `wr --fm1 watch tb303.1 decay` runs until interrupted.
In either mode, `--count N` counts the snapshot and subsequent completed
polls, including idle replies. The terminal REPL shows progress. Pipes get
only the snapshot and changes. After a stale binding or disconnect, query
the graph again and restart the watch.

`select TARGET` looks up the target's current channel. Later MIDI commands
stay on that channel even if its instrument changes. `select 3` and `channel 3`
select a channel directly. The host API and CLI number channels **1 through
16**. The current FM-1 binds its four tracks to channels 1 through 4.

| Command | Behavior |
| --- | --- |
| `hello` | Show the protocol version and available operations |
| `graph` | Print the snapshot revision, native nodes, signal connections, and outputs |
| `nodes` / `instruments` | List instance IDs, aliases, types, tracks, and MIDI channels |
| `inspect TARGET` | Print the identity, MIDI channel, ports, connections, and controls |
| `controls TARGET` / `describe TARGET` | List keys, units, domains, controller mappings, and allowed operations |
| `explain TARGET cc CONTROLLER VALUE` | Preview mapped values without sending a control change |
| `get TARGET KEY` | Read the effective value, base value, owner, and applied frame |
| `set INSTANCE KEY VALUE` | Queue a native numeric value or named choice on one instance |
| `watch TARGET KEY` | Print a snapshot and subsequent state changes |
| `select TARGET` / `select CHANNEL` | Select an instance's current channel or a channel number |
| `channel [NUMBER]` | Show or change the selected channel |
| `play` / `stop` | Send MIDI Start (restart from the beginning) / Stop |
| `note NOTE [VELOCITY] [MILLISECONDS]` | Audition a note; defaults to velocity 100 and 250 ms |
| `on NOTE [VELOCITY]` / `off NOTE` | Send an individual note-on / note-off |
| `cc CONTROLLER VALUE` | Send a MIDI control change on the selected channel |
| `panic` | Send All Notes Off (CC 123) on the selected channel |
| `help` / `quit` | Show commands / leave the REPL |

Notes and controllers use MIDI numbers 0–127; note-on velocity is 1–127.
`note` duration is timed by the host and is not sample-accurate scheduling.
MIDI Continue is not implemented. Ordinary MIDI sends report submission to the
transport, without a receipt confirming that the DSP applied the event.

On `quit`, EOF (Ctrl-D on an empty line), or Ctrl-C at the prompt, the REPL
releases the notes it started on their original channels even if the selection
changed. Abrupt process termination does not run this cleanup.
One-shot `wr on` intentionally leaves the note held for a later
`wr off` or `wr panic`. Input can also be piped into the REPL; prompts appear only
on an interactive terminal. Parse or command errors are printed and the REPL
continues; one-shot failures return a nonzero exit status.

## Library

```rust,no_run
# #[cfg(feature = "usb")]
# fn main() -> std::io::Result<()> {
use core::time::Duration;
use wavegraph_remote::{Client, UsbTransport, v2};

let timeout = Duration::from_secs(2);
let transport = UsbTransport::connect(None, timeout)?;
let mut remote = Client::new(transport);
let graph = remote.graph(timeout)?;

for node in &graph.nodes {
    println!("{}: {} ({:?})", node.alias, node.kind, node.midi_channel);
}
if let Some(voice) = graph.resolve("tb303.1") {
    let target = graph.target(voice)?;
    for control in remote.describe(target, timeout)? {
        if control.operations & v2::READ != 0 {
            let applied = remote.get(target, control.id, timeout)?;
            println!("{} = {} {}", control.key, applied.state.effective, control.unit);
        }
    }
}
for edge in graph.connections()? {
    println!("{} -> {}", edge.source, edge.destination);
}
# Ok(())
# }
# #[cfg(not(feature = "usb"))]
# fn main() {}
```

`Client<T>` owns any implementation of `Transport`. Its two operations send a
complete MIDI message and receive a complete message with a bounded wait.
Disable default features and enable `std` for the library alone, or `usb`
to include the FM-1 transport. Each transport handles its own framing,
connection lifetime and receive timeout.

### Replace a live loop on the next bar

Enable `live` in this crate and `phrases` on the desktop `wavegraph` host.
With the transport playing, resolve the instrument by name. Send the whole
phrase once. The host times the notes and keeps looping while the client
prepares another variation.

```rust,no_run
# #[cfg(feature = "live")]
# fn replace(client: &mut wavegraph_remote::Client<impl wavegraph_remote::Transport>)
#     -> Result<(), Box<dyn std::error::Error>> {
use core::time::Duration;
use wavegraph_remote::v2::live::{Beat, BeatDuration, Phrase, When};

let wait = Duration::from_secs(2);
let graph = client.graph(wait)?;
let bass = graph.target(graph.resolve("tb303.1").ok_or("missing bass")?)?;
let riff = Phrase::new(BeatDuration::whole(4))
    .accent(Beat::ZERO, 36, BeatDuration::whole(1))?;
let revision = client.launch_loop(bass, &riff, When::Bar, wait)?;
let status = client.loop_status(bass, wait)?;
if status.active == Some(revision) {
    println!("The new bass line is playing");
}
# Ok(())
# }
# fn main() {}
```

Launch another phrase on the same target to replace it. Use
`client.cancel_loop(bass, wait)` to withdraw a pending change or
`client.stop_loop(bass, When::Beat, wait)` to stop on the next beat.
Submission returns a revision before the audio thread necessarily sees it.
An immediate status read can still show the previous block. After a timeout
at commit, inspect the loop before retrying. The commit may have succeeded.

## What a snapshot describes

The firmware publishes a topology revision only after an audio block using that
configuration is accepted by the DAC. Each query retains one coherent copy for
its entire response, even if the panel changes assignments during the transfer.
The snapshot contains the nine native processes: four instrument players, the
insert rack, mixer, reverb, delay and stereo master. Internal DSP inside each
native process remains opaque.

Use `Graph::resolve` for a canonical instance ID or an exact alias. A node
can have an instance without a track, a track independent of its MIDI
channel, or no MIDI channel at all. For example, `acid` and `tb303.1`
identify the same 3389 voice. `Graph::node` always looks up an exact alias.
Use `Graph::target` to capture the current session, revision, object index,
and assignment generation together. A stale request fails. Resolve a fresh
target before starting another gesture.

`Graph::connections()` reconstructs the signal connections from the actual
bytecode and ordered native port declarations. Port numbers include message
ports, so a signal after a message port keeps its true local index. Built-in
gain and mix operations get synthetic `@gainN` / `@mixN` labels. The active
output bindings include the firmware's optional half-gain path. MIDI channels
are listed separately. The graph describes signal connections only.
Use the typed `Endpoint` fields to follow a cable. Display labels such as
`[rack.voice].out` distinguish an expanded node's scope from a public port
containing dots. These labels are for diagnostics. WGL still exposes only
the public ports of a subpatch.

The desktop uses a host session ID and the FM-1 uses its USB connection epoch.
Treat each ID as local to that connection. Changes to assignments or signal
routing, including half gain, advance `revision`. Controller values and
playback leave it unchanged. `first_frame` identifies the first accepted
audio block for that revision. Reconnect and query again after losing the
transport.

## Protocol and scope

Performance commands use ordinary MIDI messages. Discovery uses versioned SysEx
records in the development/noncommercial `0x7d` namespace, prefixed with `WG`.
Each record carries a 32-bit request ID. Binary payloads use seven-bit packing.
The `v2` module exposes the bounded codecs used by both hosts. The wire
version, signal bytecode version, and crate version advance independently.

| Request | Reply |
| --- | --- |
| Hello | Host support for reading, editing, and watching parameters |
| Graph | Begin, nodes with their aliases and ordered ports, contiguous code chunks, and End |
| Describe | Count, parameter records each followed by their choices, and End |
| Explain | Count, zero or more native parameter IDs and values, and End |
| Get | Applied frame, base value, effective value, and owner |
| Set | Queued acknowledgment |
| Watch | Full value at a newer frame, or Unchanged |
| Wait | Full value on a state change, or Unchanged at the deadline |

An Error ends any exchange. A Set timeout leaves the result unknown.
Read the applied state before deciding whether another edit is appropriate.
The client caches descriptors by definition within the active graph, so two
303s share the same metadata. Values always belong to one binding.

### Live loop records

The desktop extension leaves the v2 Hello mask unchanged. Probe with
`loop_status` on an instrument. The FM-1 firmware does not implement this
extension. All fields use little-endian order before SysEx packing.
A target contains session and graph revision (two u32s), node (u8), and
assignment generation (u32). A boundary byte is 1 for now, 2 for the next
beat, or 3 for the next four-beat bar. Beat positions and durations are
u32 numerator/denominator pairs in quarter notes, with nonzero denominators.

| Tag | Payload | Success reply |
| --- | --- | --- |
| 40 Begin | Target, boundary, positive duration, u16 action count | 75 Queued |
| 41 Chunk | u32 Begin ID, u16 action offset, 1 to 4 actions | 75 Queued |
| 42 Commit | u32 Begin ID | 79 Launched, nonzero u64 revision |
| 43 Stop | Target, boundary | 75 Queued |
| 44 Cancel | Target | 75 Queued |
| 45 Status | Target | 80 Status, active u64 revision and pending change |

Each action starts with its beat position. Follow it with a canonical
three-byte MIDI message on channel 1 (wire channel zero, release velocity 64,
CCs 0 to 119), a slide (1, key, velocity), or a native edit (2, u16 ID,
finite f32 value). Keep equal-time actions in order, including at chunk
boundaries. In a status reply, active revision zero means no active loop.
The pending change is a single zero byte if absent, otherwise a boundary
byte and a u64 revision, where zero denotes a pending stop.

Every record has its own request ID and acknowledgement or v2 Error.
One connection stages at most 4,096 actions. Offsets start at zero and
must be contiguous. A new Begin, an invalid continuation, a matching Stop
or Cancel, or disconnect discards unfinished work. A complete Commit
submits one change to the host. A disconnected client leaves previously
submitted music under host control.

### Why does `wr watch` keep asking?

OSCQuery supports optional **push** feedback over WebSockets. Send
`LISTEN` once and the server forwards OSC messages sent to that address.
Send `IGNORE` to stop.

WaveGraph follows **applied state**. Suppose a clip takes over a filter
at exactly 721 Hz, the same cutoff the program had set. The dial stays
put, but its automation light should come on. Only the *owner* changed.
On the next step the clip can raise the *effective* cutoff to 808 Hz
while the program's *base* value stays at 721 Hz.

The subscription lives in the client. `Client::subscribe` reads the first
observation. For a parameter marked `v2::WATCH`, the client has two ways
to refresh it.

| Client call | What the host checks | When the host answers |
| --- | --- | --- |
| `poll` (Watch) | Has the audio frame advanced? | On the first observation. The client filters out identical state. |
| `wait_for_change` (Wait) | Has the base value, effective value, or owner changed? | On the first difference, or with `Unchanged` at the deadline. |

By default, `wr watch` sends **Wait** when `Client::hello` advertises
`v2::WAIT`. Otherwise it calls `poll` periodically. With **long polling**,
a knob turn can wake the request on the next observed block. A stationary
knob can go 500 ms between replies. Each Wait carries the previous state,
so the host needs no subscriber list or notification queue.

Renew after either reply, retry a lost read from the last good observation,
or stop asking to unsubscribe. A sweep that returns to its starting state
between observations can go unnoticed. This works well for a display but
can lose gestures in a recording.

See [`discovery::observe`][observe] for a block-by-block example and
[`v2::Watch`][watch] for how a Wait fits in one FM-1 USB transfer.

Each desktop connection can hold one Wait while serving MIDI and other
queries. The FM-1 shares its single SysEx request slot across operations.
Ordinary MIDI still works during the wait. Neither host sends unsolicited
updates. Upgrade `wr` first when testing with earlier v2 builds. Their
strict Hello decoders reject the new operation bit, though the original
Watch request and reply formats are unchanged.

### Migration from v1

`Client::graph` now requests v2. Use `Client::graph_v1` or `wr --v1`
explicitly with older firmware. Legacy queries retain the two FM-1 alias
formats (`tb303_1` or `tb303`, `tb3032`) and the retry on an explicit
Unsupported reply. Legacy aliases have no implied instance binding.
Both protocols use `Port` entries with a kind and an optional name.
Connections borrow typed endpoints from the graph. Use their `Display`
implementation for text output. Existing bank, media, and shutdown messages
keep their original wire format.

A trusted desktop control stream can also accept an engine shutdown request.
Use `Client::request_shutdown()` or send a payload-free SysEx record of kind
7 with the usual request ID. For example, request 1 on a socket is
`0C F0 7D 57 47 01 07 01 00 00 00 00 F7` in hexadecimal, including its
length prefix. An enabled host closes the stream and stops audio and DSP. The
embedding application can join the workers through its local handle. Ordinary
desktop RPC endpoints return Unsupported unless enabled with
`Rpc::with_shutdown()`. Existing FM-1 firmware ignores this record. MIDI Stop
continues to control just the musical transport.

The firmware uses fixed buffers and preserves partially accepted USB writes.
Other outgoing MIDI and logs can run between complete discovery records. The
client applies a total query deadline and checks counts, code offsets, and
record order. It ignores ordinary MIDI and unrelated replies. USB receive
queue overflow fails the query. Each SysEx payload holds up to 80 decoded
bytes. V2 supports 256 nodes, 65,535 bytecode bytes, and 16 physical outputs.
A scoped alias fits in 80 bytes and a port name in 79. A parameter's key,
label, unit, and controller numbers share 64 bytes. Each enumerated choice
has its own record. V1 retains its 255-node and 4,096-byte program limits.
V1 supports snapshots only. Re-query after a change of assignment.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[host]: https://crates.io/crates/wavegraph
[oscquery]: https://github.com/Vidvox/OSCQueryProposal
[observe]: https://docs.rs/wavegraph-remote/latest/wavegraph_remote/discovery/fn.observe.html
[watch]: https://docs.rs/wavegraph-remote/latest/wavegraph_remote/v2/struct.Watch.html
[firmware]: https://github.com/wavegraph-audio/wavegraph/releases?q=%22wavegraph-fm1%2Fv0%22
[crate-badge]: https://img.shields.io/crates/v/wavegraph-remote?logo=rust
[crate]: https://crates.io/crates/wavegraph-remote
[docs-badge]: https://docs.rs/wavegraph-remote/badge.svg
[docs]: https://docs.rs/wavegraph-remote/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-remote.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-remote.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-remote/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-remote/LICENSE-MIT

## Media catalog

`wr library` prints a target's library-relative filenames and track IDs.
`wr metadata ID` displays normalized tags. Add `--artwork` to retrieve the
embedded cover and report its format and size. `wr play-media ALIAS ID`
plays the selected recording on that graph node. The [host player
guide](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph/src/guide/player.md)
shows how to export a directory.

With a media-enabled desktop host, use `wr play-media kenton ID` for
MIDI playback or `wr take kenton ID` to record one pass through the
external instrument. Use `wr recording` for status and `wr stop` to end
a pass early. For a continuous master recording, use `wr record` and
`wr finish`. Manual recording continues when the transport stops.
After importing a file or saving a take, `wr rescan` refreshes the open
directories. Run `wr library` again to get current IDs.

`Client::media_action` sends a `media::Action` and returns a short status.
The desktop host accepts operations only for resources the host operator
enabled. The request carries no filename, port name, or sample data.

`Client::library_entry` reads one filename per call. Start at
`media::TrackId::FIRST` and advance with the returned ID's `next()`.
`Client::track_metadata` returns the same `TrackMetadata` type as the
decoder. The caller chooses whether to include artwork and sets the time
budget for the whole transfer. Each text field is limited to 64 KiB and
the embedded cover to 8 MiB. An oversized field returns an error.

The `media` module encodes and decodes bounded SysEx records with
caller-owned buffers. A USB MIDI device can use the same records against
a mounted card. It chooses a new nonzero catalog generation at each mount,
serves metadata by index and byte offset, and accepts playback once the
first page is ready locally. Observing an ID grants no filesystem authority.
Stock FM-1 firmware requires a card storage and playback backend to serve
these requests.

Enable `library` to use `media::resolve` on a target without an allocator.
It validates the mount generation and resolves a decoded request against
`wavegraph_media::Library<S>`. The host and firmware can share this lookup
while returning their own metadata and decoder handles.
