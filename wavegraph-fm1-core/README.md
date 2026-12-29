# wavegraph-fm1-core

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Build a Rust audio app for the M-VAVE FM-1. You choose the sounds, map
the controls, and draw the screen. This crate supplies the same `no_std`
audio runtime as the [four-channel WaveGraph firmware][app].

## Start with one note

From the WaveGraph checkout, run the [tone example][tone] with a normal
host Rust toolchain. No board or audio device is required.

```sh
cargo run --locked -p wavegraph-fm1-core --example tone
cargo doc --locked -p wavegraph-fm1-core --open
```

The first command renders two blocks in memory. Look for a nonzero peak
and `stereo OK` at frames 0 and 128. The second opens the guide for this
checkout, including the firmware APIs.

| Next step | What you'll learn |
| --- | --- |
| [Hear the tone][first] | Build `tone.fwsc`, listen in the emulator or on the FM-1, and change the note. |
| [Start your own app][project] | Copy the example into a separate Cargo project and wire up the worker and audio task. |
| [Add a control][controls] | Send a fader setting to CPU1, return a peak reading to CPU0, and follow a live edit to the output. |

## Move the hardware FFT to an audio worker

Enable `wavegraph-fm1-core/fft` for the [AC791N adapter](src/fft.rs).
This feature requires Rust 1.101 or later.
The workspace pins a BSP revision with `fm1/fft`. An external app must
use the same BSP for the board and runtime. Import `Fm1Engine` from
`wavegraph_fm1_core::fft`. Wrap existing checked BSP commands in
`Fm1Plan::new` before submitting them to the engine.

Claim one static buffer with `Board::take_fft`, then move the engine
into the renderer. Prepared plans are independent of the borrow, so
both decks can share the engine sequentially on CPU1. DJFM leaves CPU0
free to decode audio in software. The optional feature selects no codec
backend and makes no peripheral claim on its own.

## Follow one block

1. **CPU0 reads the controls.** The [driver][driver] puts a snapshot in
   the free block and hands it to CPU1.
2. **CPU1 makes the sound.** Your [renderer][render] fills 128 frames
   while the hardware plays the previous block.
3. **CPU0 feeds the output.** The audio interrupt copies the [samples][block]
   to the free half of the stereo buffer, applies MASTER, and requests
   the next block. At about 44.1 kHz the cycle takes 2.9 ms.

Start with [`Runtime::boot`][boot] in RTICX `init`. The tone waits for
its first block there. The full app [starts audio asynchronously][firmware]
so the panel can run while the rack gets ready.

[app]: https://github.com/wavegraph-audio/wavegraph/tree/main/wavegraph-fm1
[tone]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1-core/examples/tone.rs
[first]: https://docs.rs/wavegraph-fm1-core/latest/wavegraph_fm1_core/guide/tone/
[project]: https://docs.rs/wavegraph-fm1-core/latest/wavegraph_fm1_core/guide/project/
[controls]: https://docs.rs/wavegraph-fm1-core/latest/wavegraph_fm1_core/guide/controls/
[driver]: https://docs.rs/wavegraph-fm1-core/latest/wavegraph_fm1_core/struct.Driver.html
[render]: https://docs.rs/wavegraph-fm1-core/latest/wavegraph_fm1_core/trait.Render.html
[block]: https://docs.rs/wavegraph-fm1-core/latest/wavegraph_fm1_core/trait.AudioBlock.html
[boot]: https://docs.rs/wavegraph-fm1-core/latest/wavegraph_fm1_core/struct.Runtime.html#method.boot
[firmware]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/src/firmware.rs

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-fm1-core?logo=rust
[crate]: https://crates.io/crates/wavegraph-fm1-core
[docs-badge]: https://docs.rs/wavegraph-fm1-core/badge.svg
[docs]: https://docs.rs/wavegraph-fm1-core/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-fm1-core.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-fm1-core.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1-core/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1-core/LICENSE-MIT
