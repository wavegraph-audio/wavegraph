# wavegraph

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Play a WaveGraph audio patch on the desktop or embed the engine in a Rust
application. The bundled 3389 rack has two TB-303 bass lines, a TR-808 and a
TR-909. The [host reference manual][docs] covers the Rust API and the player.

## Play a patch

```sh
cargo install --locked wavegraph
wavegraph                    # play 3389
wavegraph my-patch.wg --tempo 128
```

Device playback supports macOS 14.2+, 64-bit Linux and Windows. Building
requires Rust 1.95+. On Debian or Ubuntu, install `libasound2-dev` and
`pkg-config`. See the [player guide][player] for listing audio outputs, checking
a patch and controlling a running rack with `wr` on Unix.

The `media` feature adds read-only audio and MIDI exports, external MIDI
playback, and stereo master recording. The [player guide][player] walks
through a MIDI-to-CV setup using [kenton.wg](patches/kenton.wg) and
shows how to record a software mix.

## Embed the host

```toml
[dependencies]
wavegraph = { version = "0.3.0-pre", default-features = false }
```

```rust
use wavegraph::{Host, OutputMode, RACK_3389};

fn start_rack() -> std::io::Result<Host> {
    Host::start(RACK_3389, 122, OutputMode::Device)
}
```

Keep the returned [`Host`][host] alive while the rack plays.

Enable the `media` feature to access the re-exported `wavegraph-media` crate
and load an MP3 with `wavegraph::media::Load::open`.
The loader uses Symphonia to decode once into shared stereo PCM at the graph rate.
The first page is playable while decoding continues. Each playback voice or
analyzer can read the published pages at its own pace.

For an interactive instrument, `Host::start_with_editor` opens the output
with the sequencer stopped. Call `Editor::toggle_transport` on Play.
`Editor::subscribe_playback` lets a UI wait for the next change or sample
the latest submitted position and levels when drawing a frame. For a 303,
`Editor::bass_performance(alias)` starts with the bound program and follows
MIDI, clip automation and preset recalls as their audio blocks reach the output.
A controller can read the editable base, effective value and owner of each
parameter from the same snapshot. `Playback::bass_performance(node)` gives
the corresponding state alongside that block's meters and transport.
`Editor::set_303_parameter` accepts native units, including fractional cutoff
frequencies. Selecting the current sounding value leaves its owner in place.

| I want to… | Reference |
| --- | --- |
| Edit a running pattern and monitor its audio | [WG-338 desktop rack](../wg338/) |
| Use my application's Tokio runtime | [`Session`][session] |
| Send MIDI or attach a control connection | [`Control`][control] · [`Rpc`][rpc] |
| Write a `.wg` patch or look up an effect's MIDI controls | [Patch, instrument and effect reference][patches] |
| Embed the engine from C on Unix | [C API and socketpair example][c-api] |
| Embed the engine in a Ruby application | [wavegraph.rb and the `wavegraph` gem][ruby] |

The DSP traits from `wavegraph` 0.1.0, including `Process`, now live in
[`wavegraph-core`][core]. To retain `wavegraph::` imports, use
`wavegraph = { package = "wavegraph-core", version = "0.3.0-pre" }`.

## Schedule a phrase

Enable the `phrases` feature to write a part in beats or import one with
`PatternClip::to_phrase`. Import keeps the original MIDI timing and controllers.
Only the clip length comes from the step grid, so trailing rests survive.

Build the phrase and call `compile_phrase` before entering the audio callback.
It checks notes, slides, and native parameter values against the instrument.
Here a TB-303 plays an accented C for one third of a beat.

```rust
use wavegraph::{
    BUILTINS, Beat, BeatDuration, Clock, Phrase, SAMPLE_RATE, Scheduler, compile_phrase,
};

let bass = BUILTINS.find("tb303").expect("built-in bass");
let triplet = BeatDuration::new(1, 3).expect("third of a beat");
let phrase = Phrase::new(BeatDuration::whole(1))
    .accent(Beat::ZERO, 36, triplet)
    .expect("accent in range");
let events = compile_phrase(&phrase, bass).expect("valid bass part");
let mut clock = Clock::new(SAMPLE_RATE, 1);
clock.set_tempo(120);
let mut player = Scheduler::new(clock, &events).expect("ordered events");

// At 120 BPM and 44,100 Hz, a third of a beat lasts 44,100 * 60 / (120 * 3) frames.
let mut offsets = Vec::with_capacity(events.len());
player.render(8192, |frame, _| offsets.push(frame));
assert_eq!(offsets, [0, 7350]);
```

For playback, keep the scheduler across blocks and call
`player.render_into(frames, port, &mut buffer)` with preallocated storage.
Pass the returned event slice to the instrument processor for that block.

## Play and replace live loops

The experimental `live` module uses the same `phrases` feature. Prepare a
`live::Part` for each variation you want to play. Give `live::Performance`
one name per independent instrument instance, then keep the parts and the
performance alive between audio callbacks.

- `launch` starts a part or replaces the one playing under that name. Choose
  `When::Now`, `When::Beat`, or `When::Bar` for a four-beat downbeat.
- `render` advances all loops on one clock. Route each output by its name
  and frame offset. A new part starts at its own beat zero.
- `status` shows the active part and pending change. The latest valid request
  wins. Use `cancel` to discard it or `stop` to release the loop's notes.
- Send keyboard input through `input` so held keys survive stops and swaps.

This is an embeddable player. The caller owns routing, storage, and delivery
of control requests to the audio thread. See the `live` module for an example.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph?logo=rust
[crate]: https://crates.io/crates/wavegraph
[docs-badge]: https://docs.rs/wavegraph/badge.svg
[docs]: https://docs.rs/wavegraph/
[host]: https://docs.rs/wavegraph/latest/wavegraph/struct.Host.html
[session]: https://docs.rs/wavegraph/latest/wavegraph/struct.Session.html
[control]: https://docs.rs/wavegraph/latest/wavegraph/struct.Control.html
[rpc]: https://docs.rs/wavegraph/latest/wavegraph/struct.Rpc.html
[player]: https://docs.rs/wavegraph/latest/wavegraph/#play-a-patch
[patches]: https://docs.rs/wavegraph/latest/wavegraph/#write-a-patch
[c-api]: https://docs.rs/wavegraph/latest/wavegraph/#start-and-stop-the-host-from-c
[ruby]: https://github.com/wavegraph-audio/wavegraph/tree/main/wavegraph-ruby
[core]: https://docs.rs/wavegraph-core/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph/LICENSE-MIT
