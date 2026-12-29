# wavegraph.rb

[![RubyGems][gem-badge]][gem]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Play a [WaveGraph][wavegraph] rack inside Ruby or connect to a running
desktop host. Send MIDI notes to a channel, set one synth's cutoff in Hz,
and follow the filter as a clip takes over. The engine sequences notes on
its audio sample clock.

## Install

Use Ruby 3.1 or later. Each platform gem includes the engine and Remote v2 client.
Check the [published versions][versions] for your platform.

| Gem platform | Runtime |
| --- | --- |
| `arm64-darwin` | Apple silicon, macOS 14.2+ (CoreAudio) |
| `x86_64-linux-gnu`, `aarch64-linux-gnu` | glibc Linux (Ubuntu 22.04 baseline), `libasound.so.2` (ALSA), RubyGems 3.3.22+ |

In an application with a Gemfile, add the gem with Bundler.

```sh
bundle add wavegraph
```

For a standalone Ruby script, install it directly.

```sh
gem install wavegraph
```

On an Intel Mac or on musl Linux (x86-64 or AArch64), [build from the checkout][build].

## Play the factory rack

`WaveGraph.open` starts the 3389 rack with two TB-303 bass lines, a TR-808,
and a TR-909. This plays one bar, pauses the sequencer to play a note on the
first 303, then restarts the patterns at step one.

```ruby
require "wavegraph"

WaveGraph.open(bpm: 120) do |rack|
  sleep 2
  rack.stop
  rack.note_on(38, velocity: 116, channel: 1)
  sleep 0.25
  rack.note_off(38, channel: 1)
  rack.play
  sleep 2
end
```

The block returns its last value and shuts down the engine on exit, including
when the block raises. MIDI channels run from 1 to 16 and default to 1.

## Two 303s, one MIDI channel

The factory 303s listen on separate channels. Put them on the same channel
to play in unison, with one voice in each ear. A note on channel 1 plays
both voices. How do you close just the right filter?

```ruby
require "wavegraph"

duet = <<~WG
  node acid tb303 instance=tb303.1 ch=1 cutoff=721
  node harmony tb303 instance=tb303.2 ch=1 cutoff=707
  output left acid.out
  output right harmony.out
WG

WaveGraph.open(duet, headless: true) do |rack|
  right = rack.instrument("tb303.2")
  p right.explain_cc(74, 64)          # {cutoff: 721.0}

  cutoff = right[:cutoff]
  changes = cutoff.subscribe
  p changes.current.effective         # 707.0 Hz
  p cutoff.set(315.125)               # :queued

  state = changes.wait_for_change(timeout_ms: 1_000)
  p [state.frame, state.effective, state.owner] if state
  p rack.instrument("tb303.1")[:cutoff].get.effective  # still 721.0 Hz
  rack.cc(74, 64, channel: 1)         # send the CC to both voices
end
```

`explain_cc` previews the instrument's MIDI mapping without sending a CC.
`set` addresses one instance and preserves fractional Hz. A `:queued`
receipt means the host accepted the edit. The next audio block might
still be pending. Subscribe **before** writing so you can compare the
applied result with the previous state even if the engine gets there first.
If `set` times out, read back the control before deciding whether to edit
again. The command may already have taken effect.

The [duet example][duet] plays the same note three times. Listen for the
right filter to close, then for the channel CC to bring both filters to
721 Hz. Add `--headless` to check the readings without an audio device.

```sh
bundle exec ruby "$(bundle info wavegraph --path)/examples/duet.rb" --headless
```

```text
CC74 at 64 maps to 721.0 Hz. The right filter is still at 707.0 Hz.
Left 721.0 Hz (program)  Right 315.125 Hz (manual)
Left 721.0 Hz (manual)  Right 721.0 Hz (manual)
```

Notice the left filter. Its setting stayed at 721 Hz, but sending the CC
gave the player manual control.

## Discover a rack

Remote v2 borrows an idea from [OSCQuery][oscquery]. Ask the running
instrument what to draw on a control surface. A dial can get its label,
unit, range, and available operations directly from the rack. WaveGraph
carries discovery and edits over MIDI SysEx. An OSCQuery client needs a
bridge to talk to WaveGraph.

```ruby
require "wavegraph"

WaveGraph.open(headless: true) do |rack|
  graph = rack.graph
  graph.instruments.each { |i| p [i.id, i.node.alias, i.node.channel] }
  graph.connections.each { |c| puts "#{c.source} -> #{c.destination}" }

  bass = graph.instrument("tb303.1")
  bass.controls.each do |control|
    puts format("%s %g..%g %s", control.label, control.min, control.max, control.unit)
  end
  bass[:waveform].set("square") if bass[:waveform].writable?

  kit = graph.instrument("tr909.1")
  p kit.explain_cc(75, 64)  # {kick_decay: 50, snare_decay: 50, clap_decay: 50}
end
```

Each `rack.graph` call captures a fresh snapshot. Keep it to look up
several instruments in the same revision. Follow the
`tr909.1.kick` connection to `strip1.key` to see what drives the first
303's sidechain. Inspect `graph.nodes` for scoped aliases, tracks, MIDI
channels, and named inlets and outlets. `rack.instrument` looks up an
explicit instance ID. A patch can contain a node with no `instance=`
binding, in which case it appears only in the graph.

Use `control.choices` for a selector and `control.ccs` for MIDI bindings.
Check `readable?`, `writable?`, and `watchable?` before offering those
operations. The [controls example][controls] prints all the instruments
and their controls. Pass a running host's socket path to inspect that rack.

## Follow automation

A clip can take over a filter at exactly the frequency the program set.
The dial stays put, but an automation light should come on. Both `get` and
`watch` report four fields.

| Reading | Meaning |
| --- | --- |
| `base` | The editable program value, for example 721 Hz |
| `effective` | The value reaching the voice, perhaps 808 Hz on the next step |
| `owner` | `:program`, `:clip`, or `:manual` |
| `frame` | The audio frame of the observation |

To follow a running rack, turn its cutoff while this script runs. Press
Ctrl-C to stop. Reading leaves the clip in control. Echoing a reading
back as a live CC can take control away from it.

```ruby
require "wavegraph"

WaveGraph::Remote.connect do |rack|
  cutoff = rack.instrument("tb303.2")[:cutoff]
  cutoff.watch do |state|
    puts "#{state.frame}  #{state.effective} Hz  #{state.owner}"
  end
end
```

`watch` yields a snapshot, then changes in base, effective value, or
owner. Without a block it returns an `Enumerator`. `cutoff.watch.take(10)`
waits for the snapshot and nine changes. A stationary control can keep
that call waiting indefinitely.

### Why does watch keep asking?

OSCQuery offers optional WebSocket push notifications. WaveGraph keeps
the subscription in the client. When the host advertises **Wait**, the
client sends its previous state. The host can answer on the next changed
block or after up to 500 ms of quiet. The client renews the request after
either reply. On earlier v2 hosts, `watch` polls every 50 ms. Set
`interval_ms:` to choose periodic sampling explicitly. Leave the block
with `break` to stop asking.

Each connection handles one request and its replies at a time. Another
Ruby thread can still play a note, send a CC, or stop playback during a
Wait. For a panel that samples several controls on each redraw, use
`poll` on each subscription so an idle dial won't delay the others.

For one read at a time, `subscribe` gives you the initial observation in
`current`. Call `poll` to sample immediately or `wait_for_change` for a
bounded wait. `timeout_ms` is the I/O budget for that request. The host
can hold it for up to half the budget, leaving time for the reply.
A quiet reply returns `nil`. An I/O timeout raises
`WaveGraph::TimeoutError` and preserves the last observation. A sweep
can move away and back between reads, so use these readings for a display
and capture gestures separately when recording.

After a reconnect or `WaveGraph::StaleTarget`, look up the instrument
again and start a new subscription. This keeps a control from following
a slot to a replacement instrument. See the [Remote guide][remote] for
the protocol details.

## Play a bass line

Pass a WaveGraph Language (`.wg`) patch to build your own rack. Here a
square-wave 303 loops an eight-step pattern while Ruby moves its cutoff
once per beat.

```ruby
require "wavegraph"

acid = <<~WG
  node bass tb303 ch=1 wave=square resonance=0.82 steps=38!,-,38,45,38,-,50!,38
  gain trim bass.out 80
  output left trim.out
  output right trim.out
WG

bpm = 124
WaveGraph.open(acid, bpm:) do |host|
  [32, 48, 64, 80, 96, 80, 64, 48].each do |cutoff|
    host.cc(74, cutoff)
    sleep 60.0 / bpm
  end
end
```

The [patch reference][patches] lists instruments, effects, and their MIDI
controls. The [acid example][acid] shipped with the gem adds a four-on-the-floor
909 kick and uses it to sidechain the bass. Run it from your bundled application.

```sh
bundle exec ruby "$(bundle info wavegraph --path)/examples/acid.rb"
```

## Load a patch from disk

Pass `File.binread("bass.wg")` to `WaveGraph.open` to play a patch file.
To reuse it, compile it once and pass the result to each host. Each host
takes its own copy. Set `headless: true` to run at playback speed without
opening an audio device.

```ruby
require "wavegraph"

patch = WaveGraph.compile(File.binread("bass.wg"))
begin
  [110, 124].each do |tempo|
    WaveGraph.open(patch, bpm: tempo, headless: true) do |host|
      host.cc(74, 90)
    end
  end
ensure
  patch.close
end
```

Compilation errors raise `WaveGraph::InvalidPatch` with the native
diagnostic. The compiler checks the patch language at compile time.
The host checks instrument-specific options when it starts.

## Connect to a running host

`WaveGraph::Remote.connect` opens the same Unix socket as the `wr`
command. The default is `$XDG_RUNTIME_DIR/wavegraph.sock` when the
runtime directory is absolute, otherwise `~/.wavegraph.sock`. For a
host started with `wavegraph --socket /tmp/rack.sock`, pass that path.

```ruby
require "wavegraph"

WaveGraph::Remote.connect("/tmp/rack.sock") do |rack|
  p rack.instruments.map(&:id)
end
```

Leaving the block closes the connection and lets the host keep playing.
Without a block, call `close` on the returned client.

For an interactive **embedded** session, use `host = WaveGraph::Host.start`
and call `host.shutdown` when finished. The default wait is five seconds.
`shutdown(timeout_ms: 0)` requests shutdown and polls. If it returns
`false`, the handle is still live and a later call can finish the join.
Local shutdown also works after the peer socket closes.

## Upgrade from 0.1

- Replace raw `host.socket` reads and writes with graph, instrument,
  and MIDI methods. The Remote client now owns the reply stream.
  Use a Remote v2 host for discovery and parameter operations.
- Give each instrument you want to edit an explicit binding such as
  `instance=tb303.1`. Existing `tb303_1` ID fields still load. An alias
  spelled `tb303_1` keeps that exact spelling.
- Keep a nested voice and its `strip=` and `mix=` targets in the same
  patch scope. Move any referenced top-level strip or mixer alongside
  the voice.
- Check mix levels when comparing recordings. The 0.2.0 factory rack
  brings both drum kits forward and uses less master compression.

## Install from the checkout

Build on macOS 14.2+ or 64-bit Linux with Ruby 3.1+, Bundler, and Rust 1.95+.
On Debian or Ubuntu, install `pkg-config` and `libasound2-dev` for the
ALSA backend. macOS uses CoreAudio.

```sh
cd wavegraph-ruby
bundle install
bundle exec rake build
gem install ./pkg/wavegraph-*.gem
ruby examples/acid.rb
```

`rake build` packages both native libraries for the build machine. To
cross-compile, set `CARGO_BUILD_TARGET` to the Rust target triple and
configure its linker in Cargo. For Linux, point `pkg-config` at the target's
ALSA development files. The build environment determines the libc and
minimum symbol versions.

## Develop against a local host build

`WAVEGRAPH_LIBRARY` selects the host and `WAVEGRAPH_REMOTE_LIBRARY`
selects the Ruby client binding. Both paths take precedence over the
copies in a platform gem. From a Linux workspace checkout, run the
tests against a debug build.

```sh
cargo rustc -p wavegraph --locked --lib --no-default-features --features ffi --crate-type cdylib
cargo build -p wavegraph-ruby --locked
export WAVEGRAPH_LIBRARY="$PWD/target/debug/libwavegraph.so"
export WAVEGRAPH_REMOTE_LIBRARY="$PWD/target/debug/libwavegraph_ruby.so"
cd wavegraph-ruby
bundle install
bundle exec rake test
```

Use `libwavegraph.dylib` and `libwavegraph_ruby.dylib` on macOS. To build
a generic Ruby gem for an application that supplies both native libraries, run
`gem build wavegraph.gemspec` from this directory.

## Publish to RubyGems

After merging a gem version bump, push a new `wavegraph-ruby/v<VERSION>` tag.
The [release workflow][publish] builds each platform gem on its native runner,
installs it, and runs the headless tests against the installed copy. Once all
platforms pass, it publishes each tested gem through the `rubygems` environment.
RubyGems 4.1 attempts a Sigstore attestation at push time. Choose **Run workflow**
on `main` for a dry run that leaves one downloadable artifact per platform.

The release task verifies the crates.io archive for `wavegraph` 0.2.0 against
its SHA-256 checksum and builds the host with the archive's `Cargo.lock`.
It builds the Ruby client binding with the workspace lockfile and includes
dependency notices for both libraries. To reproduce the build, run
`bundle exec rake build:release` in `wavegraph-ruby/` on Ubuntu 22.04
or set `MACOSX_DEPLOYMENT_TARGET=14.2` when running it on macOS.
The gem is written to `pkg/release/`.

## License

The Ruby binding is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option. Platform gems include notices for the bundled native code
in `licenses/`.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[gem-badge]: https://img.shields.io/gem/v/wavegraph?logo=ruby
[gem]: https://rubygems.org/gems/wavegraph
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-ruby.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-ruby.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[wavegraph]: https://wavegraph.org/
[versions]: https://rubygems.org/gems/wavegraph/versions
[build]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-ruby/README.md#install-from-the-checkout
[patches]: https://docs.rs/wavegraph/0.2.0/wavegraph/#write-a-patch
[acid]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-ruby/examples/acid.rb
[duet]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-ruby/examples/duet.rb
[controls]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-ruby/examples/controls.rb
[oscquery]: https://github.com/Vidvox/OSCQueryProposal
[remote]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-remote/README.md#protocol-and-scope
[publish]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/publish-rubygem.yml
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-ruby/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-ruby/LICENSE-MIT
