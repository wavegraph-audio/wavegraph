Play a patch and control the rack from a second terminal.

# Playback

Install the player with `cargo install --locked wavegraph`. Run `wavegraph` to
play the bundled [3389 rack](crate::RACK_3389) at 122 BPM, or pass the path
to a UTF-8 `.wg` file. Ctrl-C exits. Restart the player to load edits to a file.

| Command | What it does |
| --- | --- |
| `wavegraph my-patch.wg --tempo 128` | Play the file at the given tempo (30–300 BPM). |
| `wavegraph --list-outputs` | List audio outputs and identify the system default. Playback follows the default device. |
| `wavegraph --check my-patch.wg` | Compile the file, bind its processors, print the node count and stereo buses, then exit. |
| `wavegraph --headless my-patch.wg` | Run the DSP at playback speed and discard the audio. |

From the workspace root, `cargo run --release --locked -p wavegraph -- my-patch.wg`
plays a file using the checkout. Device playback supports macOS 14.2+, 64-bit
Linux and Windows. The default build requires Rust 1.95+. Enabling `media`,
`aac`, `mp3`, or `vorbis` requires Rust 1.101+. On Debian or Ubuntu, install
`libasound2-dev` and `pkg-config`.

# Control the rack with `wr`

On Unix the player listens on a per-user socket. Install the client with
`cargo install --locked wavegraph-remote` and run `wr` in another terminal.
With the factory rack playing, enter these commands at the prompt.

```text
graph
inspect tb303.1
get tb303.1 cutoff
set tb303.1 cutoff 315.125
explain tr909.1 cc 75 64
select acid
cc 74 95
select strip1
cc 84 127
stop
play
```

`graph` shows the applied wiring, including the isolated `tr909.1.kick` signal
feeding `strip1.key`. `set` queues an edit on that instance in native units.
Use `watch tb303.1 cutoff` to follow changes as the output accepts the audio,
including changes from automation. `explain` previews the three 909 decay
changes without sending a CC.

`select acid` selects the channel assigned to the alias `acid`. Subsequent
MIDI commands reach all nodes on that channel. CC 74 moves the first bass line's cutoff,
and CC 84 switches on its strip's slicer. `play` restarts the sequences at
step one. Closing `wr` leaves the rack playing.

To run a second player, pass the same `--socket PATH` to it and its client.
Use `wavegraph --no-socket` for playback without a listener. See the
[effect controls](crate::guide::effects) and the [`wr` command reference][wr].

# Logs

The player logs playback settings, output changes, the socket path and incoming
commands to stderr at `INFO`. Each client has a connection ID. Graph queries
record the request ID and whether the first block has reached the output.
Use `-q` to suppress remote traffic while keeping playback status and warnings.
`RUST_LOG` accepts module filters, for example `RUST_LOG=warn,wavegraph::audio=info`.
`-q` still applies when verbose logging is enabled. The background log writer
can drop lines if stderr falls behind.

[wr]: https://docs.rs/wavegraph-remote/latest/wavegraph_remote/#cli

## Play a recording from a remote client

On Unix, build the host with the `media` feature and name the directory to
export. With no patch argument this starts a silent stereo node named `song`.

```sh
cargo run --locked -p wavegraph --features media -- --media-library "$HOME/Music"
```

In a second terminal, run `wr library`. Copy a track ID from its output into
these commands (the ID below is an example).

```sh
wr metadata 4c870d27-0
wr play-media song 4c870d27-0
wr stop
```

To route through other effects or a mixer, supply your own patch with one or
more `media` nodes. Each node exposes stereo signal outlets named `left` and
`right`. `play-media` starts the selected node at the beginning, even when
the sequencer is stopped. MIDI Stop stops all nodes. MIDI Start restarts the
loaded tracks along with the sequencer. Choose individual Cargo features
such as `wav,flac` to build a smaller host.

An embedding application can give `Rpc::with_media_library` an
`Arc<SongLibrary>` or call `Control::play_media` directly. Each export has
its own catalog generation. On reconnect or a card change, enumerate again
if the target rejects an old ID. A connected client can read filenames,
tags and optional embedded pictures from the export and cue its tracks.
The application controls who can connect to that endpoint.

Build with `--features media,onelibrary` to give a readable rekordbox
OneLibrary catalog precedence over directory discovery. The host reads
`WAVEGRAPH_ONELIBRARY_KEY` for an encrypted database and logs a fallback
to folder browsing. Clients use the same track IDs and metadata requests.

## Play an external instrument and record the return

On macOS and 64-bit Linux, build both binaries from the same checkout.
The `hardware` feature includes MIDI and WAV. Use `media` to include the
other audio decoders too.

```sh
cargo build --release --locked -p wavegraph --features media -p wavegraph-remote --bins
export PATH="$PWD/target/release:$PATH"
wavegraph --list-midi-outputs
wavegraph --list-inputs
mkdir -p "$HOME/MIDI" "$HOME/recorded"
```

Connect the interface's MIDI output to the converter and the instrument's
audio output to a line input. Turn on direct monitoring at the interface.
Copy a Standard MIDI File into the MIDI folder. Set the channel in
`wavegraph/patches/kenton.wg` to match the converter.

```text
node kenton external ch=1
node song media
mix leftBus kenton.left song.left
mix rightBus kenton.right song.right
output left leftBus.out
output right rightBus.out
```

Substitute the exact device names from the lists. The MIDI name belongs to
the interface driving the converter. Input numbers start at one. For a
mono synth, `--input-channel 1` copies input 1 to both channels. If omitted,
the player takes the first pair, or duplicates the only channel.

```sh
wavegraph wavegraph/patches/kenton.wg \
  --midi-library "$HOME/MIDI" --recordings "$HOME/recorded" \
  --midi-out "MIDI interface" --audio-input "Audio interface" --input-channel 1
```

The return clocks the graph. WaveGraph resamples it to 44.1 kHz if needed.
It sends no audio to the speakers in this mode, so the graph cannot feed
the interface input back into itself. Leave `song` stopped to record the
dry return. Add `--media-library DIR` to export backing tracks. Cue one
with `wr play-media song ID` to include it in the master. The two signals
add at unity gain, so leave headroom when combining them. Insert effects
before the output buses to print them with the take.

In a second terminal, use the newly built client. Replace the example ID
with the one next to your file in `library`.

```sh
target/release/wr library
target/release/wr take kenton 4c870d27-0
target/release/wr recording
```

`take` starts a new WAV and returns immediately. MIDI starts 100 ms after
the first input block. The file's tempo map determines playback time,
independent of the graph's sequencer tempo. The writer keeps the final
rest and 500 ms of release. The lead-in and hardware latency remain in
the recording. Check `wr recording` for the saved filename or an error.
`wr stop` ends a pass early and releases held notes. Use `wr play-media
kenton ID` to play without arming a take. For MIDI output alone, omit
`--audio-input`, `--input-channel`, and `--recordings` and use `--headless`.

A single `external` node accepts one metrical format 0 or 1 part. WaveGraph
remaps the part to `ch` and preserves note velocity, overlapping gates,
and same-tick order. With a velocity-sensitive MIDI-to-CV converter, use
velocity 1 for plain notes and 127 for accents. To slide, start the new
note before releasing the previous one. Controller numbers 0 through 119
pass through unchanged. Use the filter CC configured on the converter.
Multi-channel arrangements, program changes, pitch bends, SysEx, and
SMPTE timing are rejected before the first note. Limits are 8 MiB,
262144 events including metadata, and 24 hours of MIDI.

## Record a mix and refresh the library

`--recordings` works independently of the MIDI port or an input device.
For example, run the bundled rack with a recording directory.

```sh
wavegraph --recordings "$HOME/recorded"
```

Use `wr record` to start, `wr recording` to check progress, and `wr finish`
to close the WAV. Manual recording continues across transport stops and
starts. Each take captures the stereo graph master as signed 24-bit PCM.
At 44100 frames per second and six bytes per frame, the classic RIFF size
limit allows about 4.5 hours per file. Finish before that limit. A stalled
input, overrun, or write failure can leave a partial file. Check the host
log if the session exits or a take fails.

| Host option | What the client can do |
| --- | --- |
| `--media-library DIR` | Browse and cue supported audio, including a OneLibrary export when enabled. |
| `--midi-library DIR` | Browse `.mid` and `.midi` files and cue a part on the configured MIDI output. |
| `--recordings DIR` | Browse WAVs and create new takes with host-generated names. |

The three options are independent. Select the same directory for the two
read-only options to serve both formats. Supply a patch containing both
`media` and `external` when you want both types of player. The recording
directory must already exist. Keep it outside the source directories to
avoid duplicate rows. Clients can neither upload paths nor replace files.

After adding a MIDI file or finishing a recording, use `wr rescan` and
then `wr library`. Each rescan retires all previous IDs. The `midi/` and
`recorded/` prefixes are display labels. Select by ID, including to play
a saved take on a `media` node. To audition recordings separately, run
`wavegraph --media-library "$HOME/recorded"` after closing the capture
session, then use `wr library` and `wr play-media song ID`.

Embedded hosts can call `Session::export_media` with a `media::Exports`
and serve the returned `Rpc`. Use `Session::run_input_until` for an audio
return or `Session::run_until` for a software mix. A custom host can also
attach a recorder directly with `Session::set_recording_tap`.
