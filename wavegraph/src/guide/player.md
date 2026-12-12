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
Linux and Windows. Building requires Rust 1.95+ and, on Debian or Ubuntu,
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
