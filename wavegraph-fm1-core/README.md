# wavegraph-fm1-core

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Build your own Rust firmware for the M-VAVE FM-1 with WaveGraph as its DSP
engine. You choose the instruments and effects, map the panel controls, and
decide what to draw on the screen. `wavegraph-fm1-core` provides the same
`no_std` audio runtime that powers the four-channel [WaveGraph firmware][app].

Your graph runs on CPU1. On CPU0, `fm1-rticx` schedules the tasks that handle
controls, the display, and the DAC. The cores take turns owning one audio block
without allocating. At about 44.1 kHz, each block supplies 128 stereo frames,
or 2.9 ms of audio.

## Build the tone

The smallest complete firmware is [`examples/tone.rs`][tone]. Install the
`fm1-cli` packager with your host Rust toolchain, then set `RUSTC`,
`PI32V2_BIN`, and `PI32V2_TARGET` for the patched pi32v2 toolchain as
described in the [firmware build instructions][build].

```sh
git clone https://github.com/wavegraph-audio/wavegraph.git
cd wavegraph
./wavegraph-fm1-core/build-tone.sh
```

The output directory is `target/pi32v2-none/firmware/examples/`. Install
`tone.fwsc` with [M-Flasher][flasher] to hear a sustained A4 on both
channels. To record a half-second WAV on your computer, start at the WaveGraph
root. Install the [emulator's batch runner][emu] with the host compiler, then
prefix the raw binary with the 288 bytes that precede its entry point.

```sh
env -u RUSTC cargo install --locked --git https://github.com/joakimeriksson/fm1-emu fm1-emu
cd target/pi32v2-none/firmware/examples
head -c 288 /dev/zero > tone.xip.bin
cat tone.bin >> tone.xip.bin
fm1-emu --bin tone.xip.bin --entry 0x02000120 --ms 500 --wav tone.wav
```

For a first edit, change `note: 69` to `note: 81` in `tone.rs`. Rebuild and
run it again to hear A5, one octave higher.

## Follow a block through the tone firmware

1. **Bind the synth.** In RTICX `init`, call `unsafe { peer::start() }`
   once on CPU0 with interrupts masked, before `Board::take()`. A return
   value of `1` means CPU1 is ready. The example then tunes a `Monosynth`
   to the DAC's `FRAME_RATE`, decodes a one-node `Program`, and calls
   `bind_nodes` with that voice. `Tone` owns the patch and implements `Render`.
2. **Start the worker.** `dsp_worker!(static DSP: Tone)` declares the CPU1
   worker. `DSP.connect` moves `Tone` to CPU1 and gives CPU0 a driver for
   the static sample buffer (`PCM`). The graph stays fixed, so the example
   keeps only the host half of its `EditQueue<()>`. CPU0 requests the first
   block and waits for it before starting the DAC with its interrupt masked.

   ```rust
   let (_, host) = EDITS.take().split();
   let mut driver = DSP.connect(Tone(patch), PCM.take(), host);
   driver.request(|_, host| host.begin_block(|()| Ok(())));
   driver.wait_first_blocking().expect("CPU1 ready");
   let output = start_output(board.audio).expect("audio clock");
   ```

3. **Render a block on CPU1.** `Tone::render` sends `Message::NoteOn` only
   when `first_frame == 0`. The voice keeps its state and sustains the note
   across later blocks. The patch renders into one `I24` bus. `Tone` writes
   those samples into its mono `[i32; OUTPUT_FRAMES]` block in signed Q23
   format. The runtime copies each sample to both outputs. For independent
   left and right channels, use `OutputBlock`.
4. **Feed the DAC on CPU0.** RTICX hands the driver and output to the
   `Audio` task before enabling interrupts.
   When the audio DMA interrupt (`ALNK0`) fires, `driver.refill` services
   the available half of the buffer. On `Ok(Some(_))`, the task calls
   `driver.request` for the next block. `Ok(None)` means no half was due.

## Follow a fader in wavegraph-fm1

The four-channel firmware calls `DSP.connect` with its own `Renderer` and
`RenderBlock`. Its `StartAudio` task waits for the first block with
`wait_first().await` once the RTICX deadline clock is running. Follow one
fader change through the running instrument.

1. **Read the knob on CPU0.** The panel updates the channel's fader level.
   In the audio task's `driver.request` closure, `block.snapshot` copies the
   changed settings into the free block. [Panel and audio tasks][firmware]
2. **Apply the gain on CPU1.** `Renderer::render_graph` applies the mixer
   settings, renders the four channels and effects into the block's buses,
   and records the peaks for the mixer display. [Renderer source][renderer]
3. **Play the result on CPU0.** During refill, `AudioBlock::write` for
   `RenderBlock` interleaves the master buses into the DAC staging buffer.
   Once the DAC accepts the current block, the audio task publishes that
   block's peaks to the display.

## Start a separate application

From the WaveGraph workspace root, create a sibling project and use the tone
as its entry point.

```sh
cd ..
cargo new --bin --edition 2024 my-fm1
cd my-fm1
cp ../wavegraph/wavegraph-fm1-core/examples/tone.rs src/main.rs
```

Keep the generated `[package]` section in `Cargo.toml` and replace the empty
`[dependencies]` section with the following.

```toml
[dependencies]
fm1-audio = { version = "0.2.2", default-features = false }
fm1-rticx = "0.2.2"
static_cell = "2.1.1"
wavegraph-dsp = "0.1"
wavegraph-fm1-core = "0.1.1"
wavegraph-monosynth = "0.1"
wavegraph-sample = "0.1"

[profile.firmware]
inherits = "release"
opt-level = 3
codegen-units = 1
lto = true
panic = "abort"
```

Build with the helper from the checkout, then package the linked binary.
The resulting firmware is `target/pi32v2-none/firmware/my-fm1.fwsc`.

```sh
cargo generate-lockfile
WAVEGRAPH_LINK_SCRIPT=wavegraph-app-only.ld ../wavegraph/wavegraph-fm1-core/build.sh
fm1 package --app-only target/pi32v2-none/firmware/my-fm1
```

Keep the startup and refill code as you replace `Tone` with your own
`Render` implementation. For a knob-controlled filter, put a cutoff value
and a mono sample array in the block. CPU0 supplies the cutoff in
`driver.request`, CPU1 applies it in `render`, and your `AudioBlock::write`
supplies the samples to the stereo output. To extend the graph itself, try
the [DSP example that adds a gain stage][patch].

## Timing and storage

If the worker misses a deadline, the driver can write silence for that half.
Use the next `first_frame` passed to `Render::render` to advance a sequencer
past skipped frames. A graph edit is acknowledged when the DAC accepts a
current block carrying that revision. `refill_with_tap` gives you the
pre-MASTER job and post-MASTER samples after a confirmed write. A silent
fallback supplies `None` for the job.

A terminal fault holds CPU1. The four-channel app drops the driver to close
pending edits and keeps feeding silence. Keep large buses and node tables in
static storage. The app reports deadline margins and free space on the 12 KiB
worker stack in its [timing display][timing].

CPU0 can load saved settings before `DSP.connect`. A flash sector erase can
take longer than a refill interval, so pause audio on CPU0 for explicit saves.
CPU1 finishes its current block and can park in SRAM between jobs. Retry
`Error::Busy` with the same bank snapshot. The DMA and interrupt requirements
for `StoragePort::open` are in the [BSP flash storage guide][storage].

[app]: https://github.com/wavegraph-audio/wavegraph/tree/main/wavegraph-fm1
[tone]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1-core/examples/tone.rs
[patch]: https://github.com/wavegraph-audio/wavegraph/tree/main/wavegraph-dsp#rendering-a-compiled-patch
[build]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/README.md#build-and-flash
[flasher]: https://github.com/jvitkauskas/m-flasher/blob/main/docs/usage.md
[emu]: https://github.com/joakimeriksson/fm1-emu#on-your-computer
[firmware]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/src/firmware.rs
[renderer]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/src/firmware/render.rs
[timing]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/README.md#audio-timing-and-stack-measurements
[storage]: https://github.com/fm1-rust/fm1-rust/tree/main/fm1#flash-storage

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
