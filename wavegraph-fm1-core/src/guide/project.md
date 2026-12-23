Turn the tone into a separate firmware project.

Keep a working copy of the [tone](crate::guide::tone) nearby. We'll use the same
source and build scripts so that you can change one thing at a time.

# Make a sibling project

From the root of a checkout named `wavegraph`, use your host toolchain.

```sh
cd ..
cargo new --bin --edition 2024 my-fm1
cd my-fm1
cp ../wavegraph/wavegraph-fm1-core/examples/tone.rs src/main.rs
```

Keep the generated `[package]` section of `Cargo.toml`. Replace the empty
`[dependencies]` section with the following. The paths keep the example,
runtime, synth, and DSP types on the same revision, including before a
crates.io release. Adjust them if you named the checkout differently.
Cargo reads source overrides only from the root project. Copy WaveGraph's
`fm1` override here so the audio driver, worker, and RTICX share the
same board types and the runtime can use the running timer at startup.

```toml
[patch.crates-io]
fm1 = { git = "https://github.com/fm1-rust/fm1-rust", rev = "c0cb0794932fd47ef58586ca33ae72fe7ea90768" }

[dependencies]
fm1-audio = { version = "0.3.0", default-features = false }
static_cell = "2.1.1"
wavegraph-core = { path = "../wavegraph/wavegraph-core" }
wavegraph-dsp = { path = "../wavegraph/wavegraph-dsp" }
wavegraph-fm1-core = { path = "../wavegraph/wavegraph-fm1-core" }
wavegraph-voices = { path = "../wavegraph/wavegraph-voices" }

[target.'cfg(target_os = "none")'.dependencies]
fm1-rticx = "0.3.0"

[profile.firmware]
inherits = "release"
opt-level = "s"
codegen-units = 1
lto = true
panic = "abort"
```

Use `cargo run` once with your host compiler. That creates `Cargo.lock`
and exercises the oscillator. If this fails, check the paths and versions
before debugging the board.

Now set the three [firmware toolchain variables](crate::guide::tone) and run
these commands from `my-fm1` with Cargo's default target directory.

```sh
WAVEGRAPH_LINK_SCRIPT=wavegraph-app-only.ld ../wavegraph/wavegraph-fm1-core/build.sh
fm1 package --app-only target/pi32v2-none/firmware/my-fm1
```

The first command links the program and the second produces
`target/pi32v2-none/firmware/my-fm1.fwsc`. The app-only linker script is
for firmware without a separate asset image. The [four-channel rack][rack]
adds factory samples and storage partitions with its own script. Keep
the reset hook and worker stack reservations when changing the memory map.

# What runs where?

The host `main` is a test bench. On the FM-1, `no_std` removes the desktop
runtime and `no_main` lets the RTICX application supply the entry point.
RTICX binds Rust tasks to interrupt sources and hands them values from
`init`. The panic handler calls [`peer::download`](crate::peer::download).

Here is the startup sequence from [the example][tone]. In the RTICX
module, `dsp_worker!(static DSP: Tone)` declares the worker. Inside
`init`, the whole audio setup fits in these lines.

```rust,ignore
// SAFETY: RTICX enters init once on CPU0 before board acquisition with
// IRQs masked. The reset hook and linked stacks satisfy DSP.boot's contract.
let (board, startup) = unsafe { DSP.boot() };

static PCM: ConstStaticCell<[i32; OUTPUT_FRAMES]> =
    ConstStaticCell::new([0; OUTPUT_FRAMES]);
let (driver, output) = startup
    .start_blocking(board.audio, PCM.take(), Tone::new)
    .expect("start audio");
```

Follow the two calls through the rest of the app.

1. **Declare the worker.** [`dsp_worker!`](crate::dsp_worker) creates
   `DSP`, a [`Runtime<Tone>`](crate::Runtime), and the one entry point
   CPU1 will run. To layer instruments, combine them inside a single
   renderer.
2. **Acquire the board.** In RTICX `init`, call
   [`DSP.boot()`](crate::Runtime::boot) once. This is the unsafe boundary.
   The reset hook has held CPU1 while memory was initialized. CPU0 still
   has interrupts masked. The tone uses TIMER4 for the handshake before
   `Board::take` starts the application clock. For Bluetooth MIDI, take
   the board first, finish calibration with CPU1 held, and call
   [`DSP.boot_with_timers(&board.timers)`](crate::Runtime::boot_with_timers)
   once. That path reads TIMER4 without resetting it. Choose one path
   per boot, even if the handshake fails.
   Keep `board.panel` and `board.display` for any tasks that need them.
3. **Build the instrument.** Pass the audio port, the static PCM block,
   and `Tone::new` to [`start_blocking`](crate::Startup::start_blocking).
   The constructor runs on CPU0 only after a successful handshake. A
   closure like `|| MySynth::new(settings)` can capture a preset. The
   renderer must own its state or borrow static storage because it
   outlives `init`.
4. **Start the clock.** The helper sends the renderer and the first job
   to CPU1. It waits for the result before starting the digital-to-analog
   converter (DAC) muted. The first note can now take longer to initialize
   than an ordinary block without missing an audio deadline.
5. **Install the audio task.** Put the returned [`Driver`](crate::Driver)
   and `fm1_audio::Output` into `TaskInits`. RTICX enables interrupts
   after installing the tasks. The ALNK0 interrupt signals that the
   hardware has released half of its double buffer for writing.

# Keep the note playing

Direct memory access (DMA) lets the audio hardware play one half while
CPU0 fills the other. The audio task does two things in order.

- [`refill`](crate::Driver::refill) services the released half. For a
  current job this calls [`AudioBlock::write`](crate::AudioBlock::write),
  then applies MASTER. `Ok(None)` means there was no half to service.
- After `Ok(Some(half))`, finish reading `half` and call
  [`request`](crate::Driver::request) once. The closure runs only when
  CPU0 has recovered the block. Even a fixed graph calls
  [`begin_block`](crate::control::Host::begin_block) to tag the job with
  its revision. Its edit type is `()`.

The example uses `expect` to route terminal failures through its panic
handler. For a device with a display, see how to [report a fault and keep
the panel running](crate::guide::controls). To change just the sound, keep the
tasks in place and start with `Tone::new` and `Tone::render`.

[tone]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1-core/examples/tone.rs
[rack]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/build.sh
