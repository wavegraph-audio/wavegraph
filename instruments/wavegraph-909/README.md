# wavegraph-909

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A six-voice drum kit modeled on the Roland TR-909. A kick, snare, or clap
starts a synthesized voice. A hat or ride starts a cymbal recording. Each
voice has a dry output, and all six feed the mono mix on outlet 0.

## Follow a strike

| Voice | MIDI key | Dry outlet | From the circuit to the sample |
| --- | ---: | ---: | --- |
| Kick | 36 | 1 | A pitch envelope sweeps a triangle oscillator down. Diodes round the triangle, and a short noise attack marks the strike. [Follow the sweep down to 49.5 Hz][kick]. |
| Snare | 38 | 2 | Two oscillators supply the drumhead tones. High- and low-pass paths color the noise of the wires. [See why the upper tone dies away first][snare]. |
| Hand clap | 39 | 3 | Band-limited noise feeds a BA662A amplifier for the fast pulses and a separate path for the tail. [Count the four attacks from one trigger][clap]. |
| Closed and open hats | 42, 46 | 4, 5 | Roland played two regions of one ROM through a shared output circuit. WaveGraph plays two clips. A later hat cuts off the one ringing. [Try both on the same frame][choke]. |
| Ride | 51 | 6 | The original circuit used the playback address to shape the cymbal's envelope. Here the decay is already in the recording, and the ride rings across hat strikes. [Follow a cymbal sample to the output][cymbals]. |

[Roland's service notes, pp. 5-6][service] show the sound generators and
their envelope circuits. See the components in [firegroove's photograph of
the voice board][board-photo] and locate them on [Roland's board layout][board].
One control worth comparing is bass drum Tune. Roland's knob changes how
quickly the pitch sweep falls. WaveGraph's sets the frequency where it lands.
[Compare the two Tune controls][tune].

[Listen to two dry kicks, then two with parallel drive][audio]. WaveGraph
rendered one stock strike at 44.1 kHz for all four beats. On beat three the
rack mixes in a clipped copy, bringing up the tail. The sidechain still
hears the dry kick. [See the two output taps][drive]
or [reproduce the comparison][audio-example].

## Rewire the 909

Follow key 36 in [tr909.wg][wiring]. The MIDI outlet `Kick` strikes the
process that supplies the signal outlet `Kick`. The bass drum produces one
sample per frame. Two cables tap it at the same instant.

```text
connect kick.out drive.in
outlet Kick      kick.out
outlet Parallel  drive.out
```

The rack sends the clean kick through its fader to the compressor key.
For the audible mix it adds the `Parallel` return to the dry sample before
applying the fader. To give the snare that extra bite, change the cable to
`connect snare.out drive.in` and rebuild. The snare fader now controls both
branches. The compressor still follows the kick.

Next, try `node open OneShot clip=ride` in `Cymbals`. Key 46 now starts
the ride recording on the open-hat lane. Key 42 cuts it off. A ride struck
with key 51 keeps ringing because the two players share the recording and
have independent cursors.

The [build script][binding] compiles these connections into typed Rust
calls. It folds the return into the selected voice's loop so the FM-1
needs no extra audio buffer. The [interpreter test][signals] runs the
same graph as seven standalone processes. The kit still exposes its six
dry stems and undriven mono mix. Only the rack uses the parallel return.

## Play the kit

The [two-bar example][pattern] plays all six voices at 126 BPM with Fugue
State Audio's CC0 cymbals.

```sh
cargo run -q -p wavegraph-909 --example cymbals | ffplay -autoexit -nodisp -f s16le -sample_rate 44100 -i -
```

To substitute your own recordings, append `-- closed.wav open.wav ride.wav`
to the Cargo command. The [sample credits and conversion notes][credits]
cover the source recordings and how to audition hardware captures.

The [kit wiring example][outlets] schedules a strike on a particular frame
and reads its dry and mixed outputs. The [MIDI note patch][wiring] defines
the alias keys, and the [panel controls][controls] describe tuning and
decay in their native units. To read the docs from this checkout, run
`cargo doc -p wavegraph-909 --all-features --open`.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

The bundled cymbal samples are available under [CC0 1.0][cc0].

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[kick]: https://docs.rs/wavegraph-909/latest/wavegraph_909/struct.BassDrum.html#follow-one-stock-kick-at-48-khz
[tune]: https://docs.rs/wavegraph-909/latest/wavegraph_909/struct.BassDrum.html#from-the-bass-drum-circuit-to-the-dry-stem
[snare]: https://docs.rs/wavegraph-909/latest/wavegraph_909/struct.SnareDrum.html#from-two-oscillators-and-snappy-to-one-strike
[clap]: https://docs.rs/wavegraph-909/latest/wavegraph_909/struct.HandClap.html#follow-one-strike
[choke]: https://docs.rs/wavegraph-909/latest/wavegraph_909/struct.Tr909.html#method.trigger
[cymbals]: https://docs.rs/wavegraph-909/latest/wavegraph_909/struct.Samples.html#cymbal-roms-and-one-shot-playback
[drive]: https://docs.rs/wavegraph-909/latest/wavegraph_909/struct.Tr909.html#method.render_driven_mix
[outlets]: https://docs.rs/wavegraph-909/latest/wavegraph_909/struct.Tr909.html#one-strike-seven-outlets
[controls]: https://docs.rs/wavegraph-909/latest/wavegraph_909/enum.Parameter.html#controller-mapping
[pattern]: https://docs.rs/wavegraph-909/latest/wavegraph_909/constant.DEMO_PATTERN.html
[wiring]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/tr909.wg
[binding]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/patch.rs
[signals]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/tests/signals.rs
[service]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-909_service_notes.pdf#page=5
[board]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-909_service_notes.pdf#page=10
[board-photo]: https://www.flickr.com/photos/27688089@N03/2581777380/
[audio]: https://raw.githubusercontent.com/wavegraph-audio/wavegraph/main/instruments/wavegraph-909/media/kick-drive.flac
[audio-example]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/examples/kick_drive.rs
[credits]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/samples/README.md

[crate-badge]: https://img.shields.io/crates/v/wavegraph-909?logo=rust
[crate]: https://crates.io/crates/wavegraph-909
[docs-badge]: https://docs.rs/wavegraph-909/badge.svg
[docs]: https://docs.rs/wavegraph-909/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-909.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-909.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/LICENSE-MIT
[cc0]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/samples/LICENSE-CC0
